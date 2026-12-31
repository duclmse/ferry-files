//! TypeScript made into JavaScript for QuickJS (`js.rs`), by oxc: types, `enum`s and the like
//! taken out, nothing else changed. Its lines move, so each file keeps where they came from, for
//! its errors to name the lines as written.

use std::path::Path;

use oxc::allocator::Allocator;
use oxc::codegen::{Codegen, CodegenOptions};
use oxc::parser::Parser;
use oxc::semantic::SemanticBuilder;
use oxc::span::SourceType;
use oxc::transformer::{TransformOptions, Transformer};

/// How deep brackets may nest. oxc's parser recurses for each, on the stack: past what it can
/// take, a file sent to make it overflow would end Ferry.
const DEPTH: usize = 1000;

/// JavaScript made from a TypeScript file.
pub struct Made {
    pub code: String,
    /// The line, from 1, that each of `code`'s came from; 0 where none did.
    lines: Vec<u32>,
}

impl Made {
    /// The written line that `code`'s `line` (from 1) came from.
    pub fn line(&self, line: usize) -> Option<usize> {
        let n = *self.lines.get(line.checked_sub(1)?)?;
        (n > 0).then_some(n as usize)
    }
}

/// Why `source` couldn't be made into JavaScript, and the line, from 1, it's about.
pub struct Wrong {
    pub message: String,
    pub line: Option<usize>,
}

/// `source`, TypeScript as a module, made into JavaScript.
pub fn made(source: &str) -> Result<Made, Wrong> {
    // It runs inside QuickJS's module loader, where a panic can't unwind: one in oxc would end
    // the app, so it's caught here and said as the script's fault.
    std::panic::catch_unwind(|| make(source)).unwrap_or_else(|_| {
        Err(Wrong {
            message: "Ferry couldn't read it as TypeScript.".into(),
            line: None,
        })
    })
}

fn make(source: &str) -> Result<Made, Wrong> {
    if let Some(at) = too_deep(source) {
        return Err(Wrong {
            message: format!("Brackets are nested over {DEPTH} deep."),
            line: Some(line_at(source, at)),
        });
    }
    let alloc = Allocator::default();
    let path = Path::new("script.ts");
    let parsed = Parser::new(&alloc, source, SourceType::ts()).parse();
    let wrong = |d: &oxc::diagnostics::OxcDiagnostic| Wrong {
        message: d.message.to_string(),
        line: d
            .labels
            .as_ref()
            .first()
            .map(|l| line_at(source, l.offset() as usize)),
    };
    if let Some(d) = parsed.diagnostics.first() {
        return Err(wrong(d));
    }
    let mut program = parsed.program;
    let scoping = SemanticBuilder::new()
        .with_enum_eval(true)
        .build(&program)
        .semantic
        .into_scoping();
    // An import nothing uses is kept, as JavaScript keeps it: it still runs, and still fails when
    // the file isn't there. Only `import type` goes.
    let mut options = TransformOptions::default();
    options.typescript.only_remove_type_imports = true;
    let done = Transformer::new(&alloc, path, &options).build_with_scoping(scoping, &mut program);
    if let Some(d) = done.diagnostics.first() {
        return Err(wrong(d));
    }
    let out = Codegen::new()
        .with_options(CodegenOptions {
            source_map_path: Some(path.into()),
            ..CodegenOptions::default()
        })
        .build(&program);
    let count = out.code.lines().count();
    let mut lines = vec![0; count];
    if let Some(map) = &out.map {
        for t in map.get_tokens() {
            if let Some(n) = lines.get_mut(t.get_dst_line() as usize)
                && *n == 0
            {
                *n = t.get_src_line() + 1;
            }
        }
    }
    // A line without a token of its own (the end of a block) is the one before's.
    for i in 1..lines.len() {
        if lines[i] == 0 {
            lines[i] = lines[i - 1];
        }
    }
    Ok(Made {
        code: out.code,
        lines,
    })
}

fn line_at(source: &str, offset: usize) -> usize {
    let offset = offset.min(source.len());
    source.as_bytes()[..offset]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// Where brackets first nest deeper than `DEPTH`, if they do. Strings and comments aren't told
/// apart: their brackets count too, which only makes it wary sooner.
fn too_deep(source: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, b) in source.bytes().enumerate() {
        match b {
            b'(' | b'[' | b'{' => {
                depth += 1;
                if depth > DEPTH {
                    return Some(i);
                }
            }
            b')' | b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_out_types_and_keeps_the_lines() {
        let m = made(
            "import type { T } from './t';\nconst a: number = 1;\ninterface I {\n  x: string;\n}\n\
             enum E { A }\nexport const f = <U,>(x: U): U => x as U;\nconsole.log(a!, E.A);\n",
        )
        .ok()
        .unwrap();
        assert!(
            !m.code.contains("number") && !m.code.contains("interface"),
            "{}",
            m.code
        );
        assert!(m.code.contains("E[E[\"A\"] = 0]"), "{}", m.code);
        let log = m
            .code
            .lines()
            .position(|l| l.contains("console.log"))
            .unwrap()
            + 1;
        assert_eq!(m.line(log), Some(8));
        let a = m.code.lines().position(|l| l.contains("const a")).unwrap() + 1;
        assert_eq!(m.line(a), Some(2));
    }

    #[test]
    fn says_where_it_is_wrong() {
        let e = made("const a = 1;\n\nlet b = = 2;").err().unwrap();
        assert_eq!(e.line, Some(3));
        assert!(!e.message.is_empty());
        let deep = "(".repeat(50_000) + &")".repeat(50_000);
        let e = made(&deep).err().unwrap();
        assert!(e.message.contains("nested"), "{}", e.message);
    }
}
