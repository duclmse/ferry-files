use crate::metadata::Metadata;

#[derive(Debug, Clone)]
pub struct RequestEntry<'a> {
    pub metadata: Metadata<'a>,
    pub pre_script: Option<Script<'a>>,
    pub post_script: Option<Script<'a>>,
    pub request: HttpRequest<'a>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Script<'a> {
    /// JavaScript/TypeScript inline block: `> {% ... %}`
    Inline(&'a str),
    /// Script file reference: `> script.js` or `> script.lua`
    File(&'a str),
    /// Lua inline block: `> { ... }`
    LuaInline(&'a str),
}

/// The body of an HTTP request, as parsed from the `.http` file.
#[derive(Debug, PartialEq, Clone)]
pub enum Body {
    /// Plain text, JSON, XML, or URL-encoded form - sent as-is.
    Raw(String),
    /// `< path/to/file` - entire file content sent as the body at run time.
    File(String),
    /// Standard multipart/form-data body (`--boundary` blocks).
    Multipart {
        boundary: String,
        parts: Vec<MultipartPart>,
    },
    /// Shorthand `[form]` block: multipart/form-data with auto-generated boundary.
    Form { fields: Vec<FormField> },
    /// Shorthand `[form-urlencoded]` block: application/x-www-form-urlencoded.
    FormUrlEncoded { fields: Vec<(String, String)> },
}

/// A single field in a `[form]` or `[form-urlencoded]` block.
#[derive(Debug, PartialEq, Clone)]
pub struct FormField {
    pub name: String,
    pub value: FormFieldValue,
    /// Per-field attributes after the value, separated by `; `.
    /// Special keys: `filename` (→ Content-Disposition param), `Content-Type` / `type` (→ part header).
    pub attrs: Vec<(String, String)>,
}

/// Value for a `[form]` field.
#[derive(Debug, PartialEq, Clone)]
pub enum FormFieldValue {
    /// Inline text (may contain `{{var}}` placeholders).
    Text(String),
    /// `< path/to/file` - resolved to file content at run time.
    File(String),
}

/// One part inside a multipart body.
#[derive(Debug, PartialEq, Clone)]
pub struct MultipartPart {
    /// Part-level headers (`Content-Disposition`, `Content-Type`, …).
    pub headers: Vec<(String, String)>,
    pub content: PartContent,
}

/// Content of a single multipart part.
#[derive(Debug, PartialEq, Clone)]
pub enum PartContent {
    /// Inline text (including inline JSON/XML).
    Text(String),
    /// `< path/to/file` - file content inserted at run time.
    File(String),
}

/// Request headers in file order. Repeated names are all kept (e.g. two
/// `Cookie` lines) and sent in the order written.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Headers<'a>(pub Vec<(&'a str, &'a str)>);

impl<'a> Headers<'a> {
    /// Value of the last header named exactly `name` (case-sensitive), as the
    /// former map-based lookup returned.
    pub fn get(&self, name: &str) -> Option<&&'a str> {
        self.0
            .iter()
            .rev()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| v)
    }
    /// Number of header lines.
    pub fn len(&self) -> usize {
        self.0.len()
    }
    /// `true` when there are no headers.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Iterate `(name, value)` pairs in file order.
    pub fn iter(&self) -> impl Iterator<Item = (&&'a str, &&'a str)> {
        self.0.iter().map(|(k, v)| (k, v))
    }
}

impl<'h, 'a> IntoIterator for &'h Headers<'a> {
    type Item = (&'h &'a str, &'h &'a str);
    type IntoIter = std::iter::Map<
        std::slice::Iter<'h, (&'a str, &'a str)>,
        fn(&'h (&'a str, &'a str)) -> (&'h &'a str, &'h &'a str),
    >;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter().map(|(k, v)| (k, v))
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HttpRequest<'a> {
    pub request_line: RequestLine<'a>,
    pub headers: Headers<'a>,
    pub body: Option<Body>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RequestLine<'a> {
    pub method: &'a str,
    pub url: Url<'a>,
    pub http_version: Option<&'a str>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Url<'a> {
    #[allow(dead_code)]
    Raw(&'a str),
    Segments {
        host: Vec<UrlSegment<'a>>,
        path: Vec<UrlSegment<'a>>,
        query_params: Vec<UrlSegment<'a>>,
    },
}

impl<'a> Default for Url<'a> {
    fn default() -> Self {
        Url::Segments {
            host: Vec::new(),
            path: Vec::new(),
            query_params: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum UrlSegment<'a> {
    Text(&'a str),
    Variable(&'a str),
}

impl<'a> RequestLine<'a> {
    #[allow(dead_code)]
    pub(crate) fn get_verbatim_endpoint(self) -> String {
        match self.url {
            Url::Segments {
                host,
                path,
                query_params,
            } => {
                host.into_iter() //
                    .chain(path)
                    .chain(query_params)
                    .fold(String::new(), |mut ep, segment| {
                        let ch = match segment {
                            UrlSegment::Text(txt) => txt.to_owned(),
                            UrlSegment::Variable(var) => {
                                format!("{{{{{}}}}}", var)
                            }
                        };
                        ep.push_str(ch.as_str());
                        ep
                    })
            }
            Url::Raw(raw) => raw.to_owned(),
        }
    }
}
