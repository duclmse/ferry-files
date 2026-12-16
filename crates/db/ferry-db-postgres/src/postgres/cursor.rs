//! Cursors over a query's rows or a table's, a page at a time.

use super::*;

impl SqlCursor {
    pub(super) async fn fetch(&mut self, tx: &Transaction<'_>, n: usize) -> Result<Page> {
        self.used = Instant::now();
        if let Some(why) = &self.stopped {
            return Err(why.clone());
        }
        self.kept.clear();
        let Some(portal) = &self.portal else {
            return Ok(Page {
                rows: Vec::new(),
                done: true,
            });
        };
        let rows = match tx.query_portal(portal, n as i32).await {
            Ok(rows) => rows,
            Err(e) => {
                let e = plain(&e);
                self.portal = None;
                self.stopped = Some(e.clone());
                return Err(e);
            }
        };
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let at = self.rows + out.len() as u64;
            debug_assert_eq!(r.len(), self.types.len());
            out.push(read_row(r, 0, at, &mut self.kept)?);
        }
        if out.len() < n {
            self.done = true;
            self.portal = None;
        }
        self.rows += out.len() as u64;
        Ok(Page {
            rows: out,
            done: self.done,
        })
    }

    pub(super) fn stop(&mut self, why: &str) {
        if self.portal.take().is_some() && self.stopped.is_none() {
            self.stopped = Some(why.into());
        }
    }
}

impl TableCursor {
    pub(super) async fn fetch(
        &mut self,
        tx: &Transaction<'_>,
        n: usize,
    ) -> Result<(Page, Vec<Column>)> {
        self.kept.clear();
        if self.done {
            return Ok((
                Page {
                    rows: Vec::new(),
                    done: true,
                },
                Vec::new(),
            ));
        }
        let (sql, params) = self.plan.page_sql(self.after.as_deref(), self.rows, n);
        let stmt = tx.prepare(&sql).await.map_err(|e| plain(&e))?;
        let nkey = self.plan.key.len();
        if self.types.is_empty() {
            self.types = stmt.columns().iter().map(|c| c.type_().clone()).collect();
            self.names = stmt
                .columns()
                .iter()
                .skip(nkey)
                .map(|c| c.name().to_string())
                .collect();
        }
        let columns: Vec<Column> = stmt
            .columns()
            .iter()
            .skip(nkey)
            .map(|c| Column {
                name: c.name().to_string(),
                decl: Some(c.type_().name().to_string()),
            })
            .collect();
        let rows = tx
            .query(&stmt, &param_refs(&params))
            .await
            .map_err(|e| plain(&e))?;
        let mut out = Vec::with_capacity(rows.len());
        for r in &rows {
            let at = self.rows + out.len() as u64;
            out.push(read_row(r, nkey, at, &mut self.kept)?);
            if nkey > 0 {
                let key = (0..nkey)
                    .map(|i| Ok(RawParam(raw(r, i)?.map(<[u8]>::to_vec))))
                    .collect::<Result<Vec<_>>>()?;
                self.keys.push(key.clone());
                self.after = Some(key);
            }
        }
        self.rows += out.len() as u64;
        self.done = out.len() < n;
        Ok((
            Page {
                rows: out,
                done: self.done,
            },
            columns,
        ))
    }
}
