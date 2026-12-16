//! What the catalog says about a table: its columns, indexes, structure and size.

use super::*;

/// A table's oid and kind (`pg_class.relkind`).
pub(super) async fn relation(tx: &Transaction<'_>, t: &TableRef) -> Result<(u32, u8)> {
    tx.query_opt(
        "SELECT c.oid, c.relkind FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
         WHERE n.nspname = $1 AND c.relname = $2",
        &[&t.schema, &t.name],
    )
    .await
    .map_err(|e| plain(&e))?
    .map(|r| (r.get::<_, u32>(0), r.get::<_, i8>(1) as u8))
    .ok_or_else(|| format!("There's no table or view called “{}” any more.", t.name))
}

pub(super) async fn columns(tx: &Transaction<'_>, oid: u32) -> Result<Vec<ColumnInfo>> {
    let rows = tx
        .query(
            "SELECT a.attname::text, format_type(a.atttypid, a.atttypmod), a.attnotnull, \
             pg_get_expr(d.adbin, d.adrelid), \
             coalesce((SELECT k.o FROM unnest(i.indkey) WITH ORDINALITY k(n, o) \
                       WHERE k.n = a.attnum), 0)::int4 \
             FROM pg_attribute a \
             LEFT JOIN pg_attrdef d ON d.adrelid = a.attrelid AND d.adnum = a.attnum \
             LEFT JOIN pg_index i ON i.indrelid = a.attrelid AND i.indisprimary \
             WHERE a.attrelid = $1 AND a.attnum > 0 AND NOT a.attisdropped ORDER BY a.attnum",
            &[&oid],
        )
        .await
        .map_err(|e| plain(&e))?;
    Ok(rows
        .iter()
        .map(|r| ColumnInfo {
            name: r.get(0),
            decl: r.get(1),
            not_null: r.get(2),
            default: r.get(3),
            pk: r.get::<_, i32>(4) as u32,
        })
        .collect())
}

pub(super) async fn indexes(tx: &Transaction<'_>, oid: u32) -> Result<Vec<IndexInfo>> {
    let rows = tx
        .query(
            "SELECT ic.relname::text, i.indisunique, i.indisprimary, \
             ARRAY(SELECT pg_get_indexdef(i.indexrelid, k, true) \
                   FROM generate_series(1, i.indnkeyatts::int) k ORDER BY k), \
             EXISTS(SELECT 1 FROM pg_constraint con WHERE con.conindid = i.indexrelid \
                    AND con.conrelid = i.indrelid AND con.contype = 'u') \
             FROM pg_index i JOIN pg_class ic ON ic.oid = i.indexrelid \
             WHERE i.indrelid = $1 ORDER BY i.indisprimary DESC, ic.relname",
            &[&oid],
        )
        .await
        .map_err(|e| plain(&e))?;
    Ok(rows
        .iter()
        .map(|r| IndexInfo {
            name: r.get(0),
            unique: r.get(1),
            columns: r.get(3),
            origin: if r.get::<_, bool>(2) {
                "pk"
            } else if r.get::<_, bool>(4) {
                "u"
            } else {
                "c"
            }
            .into(),
        })
        .collect())
}

pub(super) async fn structure(tx: &Transaction<'_>, t: &TableRef) -> Result<Structure> {
    let (oid, kind) = relation(tx, t).await?;
    let columns = columns(tx, oid).await?;
    let indexes = indexes(tx, oid).await?;
    let err = |e: tokio_postgres::Error| plain(&e);
    let foreign = tx
        .query(
            "SELECT ARRAY(SELECT a.attname::text FROM unnest(con.conkey) WITH ORDINALITY k(n, o) \
                          JOIN pg_attribute a ON a.attrelid = con.conrelid AND a.attnum = k.n ORDER BY k.o), \
             con.confrelid::regclass::text, \
             ARRAY(SELECT a.attname::text FROM unnest(con.confkey) WITH ORDINALITY k(n, o) \
                   JOIN pg_attribute a ON a.attrelid = con.confrelid AND a.attnum = k.n ORDER BY k.o) \
             FROM pg_constraint con WHERE con.conrelid = $1 AND con.contype = 'f' ORDER BY con.conname",
            &[&oid],
        )
        .await
        .map_err(err)?
        .iter()
        .map(|r| ForeignKey {
            from: r.get(0),
            table: r.get(1),
            to: r.get(2),
        })
        .collect();
    let view = matches!(kind, b'v' | b'm');
    let mut create = Vec::new();
    if view {
        let def: String = tx
            .query_one("SELECT pg_get_viewdef($1::oid, true)", &[&oid])
            .await
            .map_err(err)?
            .get(0);
        let what = if kind == b'm' {
            "MATERIALIZED VIEW"
        } else {
            "VIEW"
        };
        create.push(format!(
            "CREATE {what} {} AS\n{}",
            from(t),
            def.trim_end().trim_end_matches(';')
        ));
    } else {
        let mut lines: Vec<String> = columns
            .iter()
            .map(|c| {
                let mut l = format!("    {} {}", quote(&c.name), c.decl);
                if c.not_null {
                    l.push_str(" NOT NULL");
                }
                if let Some(d) = &c.default {
                    let _ = write!(l, " DEFAULT {d}");
                }
                l
            })
            .collect();
        let cons = tx
            .query(
                "SELECT conname::text, pg_get_constraintdef(oid, true) FROM pg_constraint \
                 WHERE conrelid = $1 AND contype IN ('p', 'u', 'f', 'c', 'x') \
                 ORDER BY contype <> 'p', contype, conname",
                &[&oid],
            )
            .await
            .map_err(err)?;
        lines.extend(cons.iter().map(|r| {
            format!(
                "    CONSTRAINT {} {}",
                quote(&r.get::<_, String>(0)),
                r.get::<_, String>(1)
            )
        }));
        let what = match kind {
            b'f' => "FOREIGN TABLE",
            _ => "TABLE",
        };
        create.push(format!(
            "CREATE {what} {} (\n{}\n)",
            from(t),
            lines.join(",\n")
        ));
    }
    let more = tx
        .query(
            "SELECT pg_get_indexdef(i.indexrelid) FROM pg_index i \
             JOIN pg_class ic ON ic.oid = i.indexrelid \
             WHERE i.indrelid = $1 AND NOT EXISTS (SELECT 1 FROM pg_constraint c \
                 WHERE c.conindid = i.indexrelid AND c.conrelid = i.indrelid) \
             ORDER BY ic.relname",
            &[&oid],
        )
        .await
        .map_err(err)?;
    create.extend(more.iter().map(|r| r.get::<_, String>(0)));
    let triggers = tx
        .query(
            "SELECT pg_get_triggerdef(oid, true) FROM pg_trigger \
             WHERE tgrelid = $1 AND NOT tgisinternal ORDER BY tgname",
            &[&oid],
        )
        .await
        .map_err(err)?;
    create.extend(triggers.iter().map(|r| r.get::<_, String>(0)));
    Ok(Structure {
        kind: if view { "view" } else { "table" }.into(),
        columns,
        indexes,
        foreign,
        create,
        rowid: false,
    })
}

pub(super) async fn count(tx: &Transaction<'_>, t: &TableRef) -> Result<u64> {
    let r = tx
        .query_one(&format!("SELECT count(*) FROM {}", from(t)), &[])
        .await
        .map_err(|e| plain(&e))?;
    Ok(r.get::<_, i64>(0) as u64)
}
