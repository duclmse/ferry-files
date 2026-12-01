//! Servers as drives: SFTP, SMB and NFS, WebDAV, FTP, S3, Everything and fsd, and the passwords kept
//! for them in the system's keychain.

pub mod everything;
pub mod fsd_remote;
pub mod ftp;
pub mod s3;
pub mod secrets;
pub mod sftp;
pub mod smb;
pub mod web;
pub mod webdav;
