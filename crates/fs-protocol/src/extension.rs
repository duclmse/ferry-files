//! Messages between `fsd` and an extension executable, one JSON object per line: [`HostMessage`]
//! on the child's stdin, [`ExtensionReply`] on its stdout. Here rather than in fs-common so an
//! extension that is a client too (Ferry's `ferry-rules`) speaks it with no other fs crate;
//! fs-common's `extension_stdio` serves it.

use serde::{Deserialize, Serialize};

pub const EXTENSION_PROTOCOL_VERSION: u32 = 1;

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum HostMessage {
    Command {
        id: u64,
        command: String,
    },
    /// Apply the config file again (`Extension::reload`); answered like a
    /// command, with empty output.
    Reload {
        id: u64,
    },
    Shutdown,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtensionReply {
    pub id: u64,
    pub ok: bool,
    /// Text for the user when `ok`, otherwise the error message.
    pub output: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lines extensions already read and write.
    #[test]
    fn messages_keep_their_json() {
        let m = HostMessage::Command {
            id: 1,
            command: "list".into(),
        };
        assert_eq!(
            serde_json::to_string(&m).unwrap(),
            r#"{"type":"command","id":1,"command":"list"}"#
        );
        assert_eq!(
            serde_json::to_string(&HostMessage::Shutdown).unwrap(),
            r#"{"type":"shutdown"}"#
        );
        let r: ExtensionReply = serde_json::from_str(r#"{"id":2,"ok":true,"output":"x"}"#).unwrap();
        assert_eq!(r.output, "x");
    }
}
