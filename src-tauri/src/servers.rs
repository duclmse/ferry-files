//! Servers as drives: the commands that connect them, mount network shares and keep their
//! passwords. The servers themselves are ferry-core's (`servers`).

pub(crate) mod everything;
pub(crate) mod fsd_remote;
pub(crate) mod ftp;
pub(crate) mod s3;
pub(crate) mod secrets;
pub(crate) mod sftp;
pub(crate) mod smb;
pub(crate) mod webdav;
