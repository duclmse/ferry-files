//! hello_api's `.flow` files: steps that each run one request of another request file, in the
//! order their `depends_on` gives, setting variables from its answer for the steps after it.
//!
//! ```text
//! flow { name: Sign up }
//! env { base_url: https://api.example.com }
//! step register {
//!   file: auth/register.http
//!   entry: Register
//!   capture { user_id: res.body.id }
//! }
//! parallel notify {
//!   depends_on: register
//!   step email { file: email/welcome.http }
//! }
//! ```
//!
//! Or the same as JSON: `{"name", "env", "nodes": [{"type": "step" | "parallel", ...}]}`.
//! hello_api's own reader (`hello_client::flow_parser`) knows no places in the text, so this one
//! is Ferry's: a selection picks the steps it touches.

use super::Response;
use serde_json::Value;
use std::ops::Range;

/// A flow, its steps in the order they run.
#[derive(Debug, Clone, Default)]
pub struct Flow {
    pub name: Option<String>,
    pub env: Vec<(String, String)>,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub id: String,
    /// The request file, from the flow's folder.
    pub file: String,
    /// The request's name in it; None: its first.
    pub entry: Option<String>,
    /// Variables set from its answer.
    pub capture: Vec<(String, Capture)>,
    /// Where it's written.
    pub at: Range<usize>,
}

/// What of an answer a step's `capture` takes.
#[derive(Debug, Clone, PartialEq)]
pub enum Capture {
    /// `res.status`
    Status,
    /// `res.headers.NAME`, named in any case.
    Header(String),
    /// `res.body` or `res.body.a.b`: the JSON body or a value in it.
    Body(Vec<String>),
}

impl Capture {
    fn read(s: &str) -> Result<Capture, String> {
        let s = s.trim();
        if s == "res.status" {
            Ok(Capture::Status)
        } else if let Some(h) = s.strip_prefix("res.headers.").filter(|h| !h.is_empty()) {
            Ok(Capture::Header(h.to_string()))
        } else if s == "res.body" {
            Ok(Capture::Body(vec![]))
        } else if let Some(p) = s.strip_prefix("res.body.") {
            Ok(Capture::Body(p.split('.').map(str::to_string).collect()))
        } else {
            Err(format!(
                "\"{s}\" isn't something an answer has: write res.status, res.body, res.body.NAME \
                 or res.headers.NAME"
            ))
        }
    }

    /// Its value in answer `r`; None when the answer hasn't it. A string comes without quotes,
    /// other JSON as JSON.
    pub fn of(&self, r: &Response) -> Option<String> {
        match self {
            Capture::Status => Some(r.status.to_string()),
            Capture::Header(name) => r
                .headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.clone()),
            Capture::Body(path) => {
                let body: Value = serde_json::from_str(&r.body).ok()?;
                let mut at = &body;
                for key in path {
                    at = match at {
                        Value::Array(a) => a.get(key.parse::<usize>().ok()?)?,
                        _ => at.get(key.as_str())?,
                    };
                }
                Some(at.as_str().map_or_else(|| at.to_string(), str::to_string))
            }
        }
    }
}

/// One node of the flow: a step, or a `parallel` group of them.
struct Node {
    id: String,
    after: Vec<String>,
    steps: Vec<Step>,
}

/// Reads flow `text`: steps in the order they run (each after those it depends on, else in
/// file order). Errors name the step and the line.
pub fn read(text: &str) -> Result<Flow, String> {
    let (mut flow, nodes) = if text.trim_start().starts_with('{') {
        json(text)?
    } else {
        native(text)?
    };
    flow.steps = ordered(nodes)?;
    if flow.steps.is_empty() {
        return Err("This flow has no steps: write step NAME { file: some.http }.".into());
    }
    Ok(flow)
}

/// The steps of `nodes`, those each depends on first.
fn ordered(nodes: Vec<Node>) -> Result<Vec<Step>, String> {
    let mut depth: Vec<Option<usize>> = vec![None; nodes.len()];
    fn depth_of(
        n: usize,
        nodes: &[Node],
        depth: &mut [Option<usize>],
        seen: &mut Vec<usize>,
    ) -> Result<usize, String> {
        if let Some(d) = depth[n] {
            return Ok(d);
        }
        if seen.contains(&n) {
            return Err(format!(
                "Step {} depends on itself, through the steps it depends on.",
                nodes[n].id
            ));
        }
        seen.push(n);
        let mut d = 0;
        for after in &nodes[n].after {
            let m = nodes
                .iter()
                .position(|o| &o.id == after || o.steps.iter().any(|s| &s.id == after))
                .ok_or_else(|| {
                    format!(
                        "Step {} depends on {after}, which isn't a step here.",
                        nodes[n].id
                    )
                })?;
            d = d.max(depth_of(m, nodes, depth, seen)? + 1);
        }
        seen.pop();
        depth[n] = Some(d);
        Ok(d)
    }
    for n in 0..nodes.len() {
        depth_of(n, &nodes, &mut depth, &mut vec![])?;
    }
    let mut order: Vec<usize> = (0..nodes.len()).collect();
    order.sort_by_key(|&n| depth[n]);
    let mut nodes: Vec<Option<Node>> = nodes.into_iter().map(Some).collect();
    Ok(order
        .into_iter()
        .flat_map(|n| nodes[n].take().map(|n| n.steps).unwrap_or_default())
        .collect())
}

/// A piece of a block's text: a `key: value` line, or `head { body }`.
enum Piece {
    Line(Range<usize>),
    Block {
        head: String,
        body: Range<usize>,
        all: Range<usize>,
    },
}

/// The pieces of `text[range]`, comments (`#`, `//`) and blank lines left out. A line is a block
/// when a `{` comes before any `:`, so `host: {{base}}` is a value.
fn pieces(text: &str, range: Range<usize>) -> Result<Vec<Piece>, String> {
    let mut out = vec![];
    let mut at = range.start;
    while at < range.end {
        let rest = &text[at..range.end];
        let line_end = rest.find('\n').map_or(range.end, |i| at + i);
        let line = text[at..line_end].trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            at = line_end + 1;
            continue;
        }
        let brace = text[at..line_end].find('{');
        let colon = text[at..line_end].find(':');
        match brace {
            Some(b) if colon.is_none_or(|c| b < c) => {
                let open = at + b;
                let mut depth = 0usize;
                let mut close = None;
                for (i, c) in text[open..range.end].char_indices() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                close = Some(open + i);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let close = close.ok_or_else(|| {
                    format!("The {{ on line {} is never closed.", line_of(text, open))
                })?;
                let start = at + (text[at..].len() - text[at..].trim_start().len());
                out.push(Piece::Block {
                    head: text[at..open].trim().to_string(),
                    body: open + 1..close,
                    all: start..close + 1,
                });
                at = close + 1;
            }
            _ => {
                out.push(Piece::Line(at..line_end));
                at = line_end + 1;
            }
        }
    }
    Ok(out)
}

fn line_of(text: &str, at: usize) -> usize {
    text[..at].matches('\n').count() + 1
}

/// `key: value` of line `r`.
fn pair(text: &str, r: &Range<usize>) -> Result<(String, String), String> {
    let line = text[r.clone()].trim();
    let (k, v) = line.split_once(':').ok_or_else(|| {
        format!(
            "Line {} isn't \"name: value\": {line}",
            line_of(text, r.start)
        )
    })?;
    Ok((k.trim().to_string(), v.trim().to_string()))
}

/// `depends_on`'s value: a name, or `[a, b]`.
fn names(v: &str) -> Vec<String> {
    v.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn native(text: &str) -> Result<(Flow, Vec<Node>), String> {
    let mut flow = Flow::default();
    let mut nodes = vec![];
    for piece in pieces(text, 0..text.len())? {
        let Piece::Block { head, body, all } = piece else {
            continue;
        };
        let mut words = head.split_whitespace();
        match (words.next(), words.next()) {
            (Some("flow"), None) => {
                for p in pieces(text, body)? {
                    if let Piece::Line(r) = p {
                        let (k, v) = pair(text, &r)?;
                        if k == "name" {
                            flow.name = Some(v);
                        }
                    }
                }
            }
            (Some("env"), None) => {
                for p in pieces(text, body)? {
                    if let Piece::Line(r) = p {
                        flow.env.push(pair(text, &r)?);
                    }
                }
            }
            (Some("step"), Some(id)) => {
                let (step, after) = native_step(text, id, body, all)?;
                nodes.push(Node {
                    id: id.to_string(),
                    after,
                    steps: vec![step],
                });
            }
            (Some("parallel"), Some(id)) => {
                let mut node = Node {
                    id: id.to_string(),
                    after: vec![],
                    steps: vec![],
                };
                for p in pieces(text, body)? {
                    match p {
                        Piece::Line(r) => {
                            let (k, v) = pair(text, &r)?;
                            if k == "depends_on" {
                                node.after = names(&v);
                            }
                        }
                        Piece::Block { head, body, all } => {
                            let mut w = head.split_whitespace();
                            if let (Some("step"), Some(id)) = (w.next(), w.next()) {
                                // A group's steps run after what the group depends on.
                                node.steps.push(native_step(text, id, body, all)?.0);
                            }
                        }
                    }
                }
                nodes.push(node);
            }
            // hello_api passes over sections it doesn't know too.
            _ => {}
        }
    }
    Ok((flow, nodes))
}

fn native_step(
    text: &str,
    id: &str,
    body: Range<usize>,
    all: Range<usize>,
) -> Result<(Step, Vec<String>), String> {
    let mut file = None;
    let mut entry = None;
    let mut after = vec![];
    let mut capture = vec![];
    for p in pieces(text, body)? {
        match p {
            Piece::Line(r) => match pair(text, &r)? {
                (k, v) if k == "file" => file = Some(v),
                (k, v) if k == "entry" => entry = Some(v),
                (k, v) if k == "depends_on" => after = names(&v),
                _ => {}
            },
            Piece::Block { head, body, .. } if head == "capture" => {
                for p in pieces(text, body)? {
                    if let Piece::Line(r) = p {
                        let (var, expr) = pair(text, &r)?;
                        let c = Capture::read(&expr).map_err(|e| {
                            format!("Step {id}, line {}: {e}", line_of(text, r.start))
                        })?;
                        capture.push((var, c));
                    }
                }
            }
            Piece::Block { .. } => {}
        }
    }
    let file = file.ok_or_else(|| {
        format!(
            "Step {id} (line {}) has no file: write file: some.http in it.",
            line_of(text, all.start)
        )
    })?;
    Ok((
        Step {
            id: id.to_string(),
            file,
            entry,
            capture,
            at: all,
        },
        after,
    ))
}

fn json(text: &str) -> Result<(Flow, Vec<Node>), String> {
    let root: Value =
        serde_json::from_str(text).map_err(|e| format!("This flow's JSON can't be read: {e}"))?;
    let mut flow = Flow {
        name: root.get("name").and_then(Value::as_str).map(str::to_string),
        ..Flow::default()
    };
    if let Some(env) = root.get("env").and_then(Value::as_object) {
        for (k, v) in env {
            flow.env.push((
                k.clone(),
                v.as_str().map_or_else(|| v.to_string(), str::to_string),
            ));
        }
    }
    let list = root
        .get("nodes")
        .and_then(Value::as_array)
        .ok_or("This flow has no \"nodes\" list.")?;
    // Each step is placed at its id's text, up to the next one's.
    let mut from = 0;
    let mut nodes = vec![];
    let mut step = |v: &Value| -> Result<(Step, Vec<String>), String> {
        let id = v
            .get("id")
            .and_then(Value::as_str)
            .ok_or("A step of this flow has no \"id\".")?
            .to_string();
        let file = v
            .get("file")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("Step {id} has no \"file\"."))?
            .to_string();
        let mut capture = vec![];
        for (var, e) in v
            .get("capture")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
        {
            let e = e.as_str().unwrap_or_default();
            capture.push((
                var.clone(),
                Capture::read(e).map_err(|e| format!("Step {id}: {e}"))?,
            ));
        }
        let needle = serde_json::to_string(&id).unwrap_or_default();
        let at = text[from..].find(&needle).map(|i| from + i);
        if let Some(i) = at {
            from = i + 1;
        }
        Ok((
            Step {
                entry: v.get("entry").and_then(Value::as_str).map(str::to_string),
                id,
                file,
                capture,
                at: at.map_or(0..0, |i| i..i + 1),
            },
            json_after(v.get("depends_on")),
        ))
    };
    for v in list {
        match v.get("type").and_then(Value::as_str) {
            Some("parallel") => {
                let id = v.get("id").and_then(Value::as_str).unwrap_or_default();
                let mut steps = vec![];
                for s in v
                    .get("steps")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    steps.push(step(s)?.0);
                }
                nodes.push(Node {
                    id: id.to_string(),
                    after: json_after(v.get("depends_on")),
                    steps,
                });
            }
            _ => {
                let (s, after) = step(v)?;
                nodes.push(Node {
                    id: s.id.clone(),
                    after,
                    steps: vec![s],
                });
            }
        }
    }
    // Up to the next step's place, so a selection anywhere in one picks it.
    let mut placed: Vec<&mut Step> = nodes
        .iter_mut()
        .flat_map(|n| n.steps.iter_mut())
        .filter(|s| !s.at.is_empty())
        .collect();
    placed.sort_by_key(|s| s.at.start);
    for n in 0..placed.len() {
        let end = placed.get(n + 1).map_or(text.len(), |s| s.at.start);
        placed[n].at.end = end;
    }
    Ok((flow, nodes))
}

fn json_after(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => vec![],
    }
}
