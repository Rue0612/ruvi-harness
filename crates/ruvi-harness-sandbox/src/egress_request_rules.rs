//! What an agent may ask of a credential host (harness ADR 0014).
//!
//! The proxy adds the user's API key to these requests, so it accepts only the
//! Anthropic Messages conversation: sending messages, counting tokens and
//! listing models. A body that makes the server contact another address, run
//! code or open stored files is refused, and so is one the server could read
//! differently from this parser. The body itself is never rewritten.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::fmt;

use serde::de::{DeserializeSeed, Deserializer, Error as _, MapAccess, SeqAccess, Visitor};

use crate::canary::{ScanVerdict, SecretScanner};

/// Paths that take a conversation as a `POST`.
const CONVERSATION_PATHS: &[&str] = &["/v1/messages", "/v1/messages/count_tokens"];
/// The only query string Claude Code adds to [`CONVERSATION_PATHS`].
const BETA_QUERY: &str = "beta=true";
/// Path that lists models; `/<id>` after it names one.
const MODELS_PATH: &str = "/v1/models";

/// Fields that hand the request to remote servers or a server-side container.
const REFUSED_FIELDS: &[&str] = &["mcp_servers", "container"];
/// `type` of content the server would fetch from a link or from stored files.
const REFUSED_CONTENT: &[&str] = &["url", "file", "container_upload"];
/// Field holding a list of tool definitions.
const TOOLS_FIELD: &str = "tools";
/// Field holding one tool defined in the middle of a conversation.
const INLINE_TOOL_FIELD: &str = "definition";
/// `type` of a tool the agent defines and runs itself (also the default).
const CUSTOM_TOOL: &str = "custom";
/// Dated tool types that run in the agent, or that stay inside the model's API.
const ALLOWED_TOOL_PREFIXES: &[&str] = &[
    "bash_",
    "text_editor_",
    "memory_",
    "tool_search_tool_",
    "advisor_",
];
/// Fields with the agent's own data, such as a tool's arguments or a schema.
/// The server never acts on them, so any JSON is fine there.
const OPAQUE_FIELDS: &[&str] = &["input", "input_schema", "input_examples", "schema"];

/// Why a credential-host request was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RequestRuleError {
    /// The request violated structural or policy rules for credential hosts.
    Refused(&'static str),
    /// A decoded JSON key or string value triggered the secret/canary scanner.
    SecretLeak(ScanVerdict),
}

/// Checks a request to a credential host, or says why it is refused.
pub(crate) fn check_request(
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: &[u8],
    scanner: &SecretScanner<'_>,
) -> Result<(), RequestRuleError> {
    let (path, query) = match path.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (path, None),
    };
    if method == "GET" && is_models_path(path) && query.is_none_or(is_plain_query) {
        return if body.is_empty() {
            Ok(())
        } else {
            Err(RequestRuleError::Refused(
                "a model list request takes no body",
            ))
        };
    }
    let is_conversation = method == "POST" && CONVERSATION_PATHS.contains(&path);
    if !is_conversation || query.is_some_and(|query| query != BETA_QUERY) {
        return Err(RequestRuleError::Refused(
            "only model conversations, token counts and model lists are allowed here",
        ));
    }
    if !is_plain_json(headers) {
        return Err(RequestRuleError::Refused(
            "the request must be uncompressed UTF-8 application/json",
        ));
    }
    check_body(body, scanner)
}

fn is_models_path(path: &str) -> bool {
    let Some(rest) = path.strip_prefix(MODELS_PATH) else {
        return false;
    };
    rest.is_empty()
        || rest.strip_prefix('/').is_some_and(|id| {
            id.starts_with(|c: char| c.is_ascii_alphanumeric())
                && id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
}

fn is_plain_query(query: &str) -> bool {
    query
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'=' | b'&'))
}

/// `true` when the headers leave only one way to read the body.
fn is_plain_json(headers: &[(String, String)]) -> bool {
    let mut content_types = headers
        .iter()
        .filter(|(name, _)| name.eq_ignore_ascii_case("content-type"));
    let (Some((_, content_type)), None) = (content_types.next(), content_types.next()) else {
        return false;
    };
    let normalized = content_type.to_ascii_lowercase().replace(' ', "");
    matches!(
        normalized.as_str(),
        "application/json" | "application/json;charset=utf-8"
    ) && !headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("content-encoding"))
}

fn check_body(body: &[u8], scanner: &SecretScanner<'_>) -> Result<(), RequestRuleError> {
    let refusal = Cell::new("the request must be one JSON object without repeated fields");
    let leak = RefCell::new(None);
    let walk = Walk {
        place: Place::Plain,
        refusal: &refusal,
        scanner,
        leak: &leak,
    };
    let mut parser = serde_json::Deserializer::from_slice(body);
    let checked = walk
        .deserialize(&mut parser)
        .and_then(|seen| parser.end().map(|()| seen));
    if let Some(verdict) = leak.into_inner() {
        return Err(RequestRuleError::SecretLeak(verdict));
    }
    match checked {
        Ok(Seen::Object) => {
            if scanner.has_structural_secret()
                && let Ok(raw) = std::str::from_utf8(body)
            {
                let verdict = scanner.scan_str_raw_only(raw);
                if verdict != ScanVerdict::Clean {
                    return Err(RequestRuleError::SecretLeak(verdict));
                }
            }
            Ok(())
        }
        _ => Err(RequestRuleError::Refused(refusal.get())),
    }
}

fn is_allowed_tool(kind: Option<&Seen>) -> bool {
    match kind {
        None | Some(Seen::Null) => true,
        Some(Seen::Text(kind)) => {
            kind == CUSTOM_TOOL
                || ALLOWED_TOOL_PREFIXES
                    .iter()
                    .any(|prefix| kind.starts_with(prefix))
        }
        Some(_) => false,
    }
}

/// What a JSON value stands for in the request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Place {
    Plain,
    ToolList,
    Tool,
    Opaque,
}

/// What the rules need to know about a value already checked.
enum Seen {
    Null,
    Text(String),
    EmptyList,
    Object,
    Other,
}

/// Checks a value while it is parsed. It never builds the whole tree, whose
/// size an agent could blow up with a small body.
#[derive(Clone, Copy)]
struct Walk<'a> {
    place: Place,
    /// Why the request is refused, once parsing stops with an error.
    refusal: &'a Cell<&'static str>,
    scanner: &'a SecretScanner<'a>,
    /// First non-clean secret verdict seen in any decoded JSON key or string.
    leak: &'a RefCell<Option<ScanVerdict>>,
}

impl Walk<'_> {
    const fn at(self, place: Place) -> Self {
        Self { place, ..self }
    }

    fn refuse<E: serde::de::Error>(self, reason: &'static str) -> E {
        self.refusal.set(reason);
        E::custom(reason)
    }

    fn scan_text<E: serde::de::Error>(self, text: &str) -> Result<(), E> {
        let verdict = self.scanner.scan_str(text);
        if verdict != ScanVerdict::Clean {
            *self.leak.borrow_mut() = Some(verdict);
            return Err(E::custom("secret/canary leak blocked"));
        }
        Ok(())
    }

    fn check_field<E: serde::de::Error>(self, name: &str, value: &Seen) -> Result<(), E> {
        if REFUSED_FIELDS.contains(&name) && !matches!(value, Seen::Null | Seen::EmptyList) {
            return Err(self.refuse("remote MCP servers and server containers are not allowed"));
        }
        match value {
            Seen::Text(kind) if name == "type" && REFUSED_CONTENT.contains(&kind.as_str()) => {
                Err(self.refuse("content by link or stored file is not allowed; send it inline"))
            }
            _ => Ok(()),
        }
    }
}

impl<'de> DeserializeSeed<'de> for Walk<'_> {
    type Value = Seen;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Seen, D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for Walk<'_> {
    type Value = Seen;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("JSON without repeated fields")
    }

    fn visit_unit<E>(self) -> Result<Seen, E> {
        Ok(Seen::Null)
    }

    fn visit_bool<E>(self, _: bool) -> Result<Seen, E> {
        Ok(Seen::Other)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Seen, E> {
        Ok(Seen::Other)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Seen, E> {
        Ok(Seen::Other)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Seen, E> {
        Ok(Seen::Other)
    }

    fn visit_str<E: serde::de::Error>(self, text: &str) -> Result<Seen, E> {
        self.scan_text(text)?;
        if self.place == Place::Opaque {
            return Ok(Seen::Other);
        }
        Ok(Seen::Text(text.to_owned()))
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Seen, A::Error> {
        let item = self.at(match self.place {
            Place::ToolList => Place::Tool,
            Place::Opaque => Place::Opaque,
            Place::Plain | Place::Tool => Place::Plain,
        });
        let mut seen = Seen::EmptyList;
        while seq.next_element_seed(item)?.is_some() {
            seen = Seen::Other;
        }
        Ok(seen)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Seen, A::Error> {
        if self.place == Place::Opaque {
            while let Some(name) = map.next_key::<String>()? {
                self.scan_text(&name)?;
                map.next_value_seed(self)?;
            }
            return Ok(Seen::Object);
        }
        let mut names = BTreeSet::new();
        let mut kind = None;
        while let Some(name) = map.next_key::<String>()? {
            self.scan_text(&name)?;
            if names.contains(&name) {
                // Parsers disagree on which copy counts.
                return Err(A::Error::custom("repeated field"));
            }
            if OPAQUE_FIELDS.contains(&name.as_str()) {
                map.next_value_seed(self.at(Place::Opaque))?;
            } else {
                let value = map.next_value_seed(self.at(match name.as_str() {
                    TOOLS_FIELD => Place::ToolList,
                    INLINE_TOOL_FIELD => Place::Tool,
                    _ => Place::Plain,
                }))?;
                self.check_field(&name, &value)?;
                if name == "type" {
                    kind = Some(value);
                }
            }
            names.insert(name);
        }
        if self.place == Place::Tool && !is_allowed_tool(kind.as_ref()) {
            return Err(self.refuse("tools that run on the server are not allowed"));
        }
        Ok(Seen::Object)
    }
}

#[cfg(test)]
#[path = "egress_request_rules_tests.rs"]
mod tests;
