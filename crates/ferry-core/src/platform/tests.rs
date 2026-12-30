use super::*;

#[test]
fn reads_df() {
    let out = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s1 971350180 500000000 400000000 56% /\n";
    assert_eq!(parse_df(out), Some((400000000 * 1024, 971350180 * 1024)));
    assert_eq!(parse_df("header only\n"), None);
}

#[cfg(not(windows))]
#[test]
fn app_paths_are_the_computers() {
    assert_eq!(native("/a/b"), PathBuf::from("/a/b"));
    assert_eq!(app_path(Path::new("/a/b")), "/a/b");
}

#[test]
fn finds_the_file_system_holding_a_folder() {
    assert!(holds("/Volumes/STICK", "/Volumes/STICK/DCIM"));
    assert!(holds("/Volumes/STICK", "/Volumes/STICK"));
    assert!(!holds("/Volumes/STICK", "/Volumes/STICK 2/a"));
    assert!(holds("/", "/Users/me"));
    // A folder that isn't there yet is on its parent's disk.
    let here = app_path(&std::env::temp_dir());
    let fs = fs_type(&here);
    #[cfg(target_os = "macos")]
    assert!(fs.is_some());
    assert_eq!(fs_type(&format!("{here}/not/there")), fs);
}

#[cfg(windows)]
#[test]
fn drives_are_top_folders() {
    assert_eq!(native("/C:/Users/me"), PathBuf::from(r"C:\Users\me"));
    assert_eq!(native("/C:"), PathBuf::from(r"C:\"));
    assert_eq!(app_path(Path::new(r"C:\Users\me")), "/C:/Users/me");
    assert_eq!(app_path(Path::new(r"\\?\D:\x\")), "/D:/x");
}

#[cfg(windows)]
#[test]
fn long_paths_go_in_the_form_without_a_limit() {
    let of = |p: &str| {
        let w = wide(Path::new(p));
        String::from_utf16(w.strip_suffix(&[0]).unwrap()).unwrap()
    };
    let long = "n".repeat(255);
    assert_eq!(of(r"C:\a\b.txt"), r"C:\a\b.txt");
    assert_eq!(of(&format!("C:/a/{long}")), format!(r"\\?\C:\a\{long}"));
    assert_eq!(
        of(&format!(r"\\nas\Photos\{long}")),
        format!(r"\\?\UNC\nas\Photos\{long}")
    );
    let whole = format!(r"\\?\C:\{long}");
    assert_eq!(of(&whole), whole);
}

#[cfg(windows)]
#[test]
fn network_shares_keep_their_server() {
    assert_eq!(
        app_path(Path::new(r"\\nas\Photos\a.jpg")),
        "//nas/Photos/a.jpg"
    );
    assert_eq!(app_path(Path::new(r"\\?\UNC\nas\Photos\")), "//nas/Photos");
    assert_eq!(
        native("//nas/Photos/a.jpg"),
        PathBuf::from(r"\\nas\Photos\a.jpg")
    );
    assert_eq!(native("/C:/x"), PathBuf::from(r"C:\x"));
}

#[test]
fn reads_network_mounts() {
    let mount = "/dev/disk3s1s1 on / (apfs, sealed, local)\n//me@nas._smb._tcp.local/Photos on /Volumes/Photos 1 (smbfs, nodev, nosuid, mounted by me)\n\
                     nas:/export/media/ on /Volumes/media (nfs, nodev, nosuid, mounted by me)\n\
                     https://cloud.example.com/dav/ on /Volumes/dav (webdav, nodev, noexec, nosuid, mounted by me)\n\
                     map auto_home on /System/Volumes/Data/home (autofs, automounted, nobrowse)\n";
    assert_eq!(
        net_in_mount(mount),
        vec![
            (
                "smb://me@nas._smb._tcp.local/Photos".to_string(),
                "/Volumes/Photos 1".to_string()
            ),
            (
                "nfs://nas/export/media".to_string(),
                "/Volumes/media".to_string()
            ),
            (
                "https://cloud.example.com/dav/".to_string(),
                "/Volumes/dav".to_string()
            ),
        ]
    );
    let net = "Status       Local     Remote                    Network\n-----\nOK           Z:        \\\\nas\\Photos              Microsoft Windows Network\n\
                   OK           Y:        \\\\nas\\export\\media        NFS Network\nThe command completed successfully.\n";
    assert_eq!(
        net_in_net_use(net),
        vec![
            ("smb://nas/Photos".to_string(), "/Z:".to_string()),
            ("nfs://nas/export/media".to_string(), "/Y:".to_string()),
        ]
    );
    let proc = "/dev/sdb1 /media/me/STICK vfat rw 0 0\nnas:/export /home/me/nas nfs4 rw 0 0\n//nas/Photos /mnt/photos cifs rw 0 0\nme@box:/srv /home/me/box fuse.sshfs rw 0 0\n";
    assert_eq!(
        net_in_proc(proc),
        vec![
            ("nfs://nas/export".to_string(), "/home/me/nas".to_string()),
            ("smb://nas/Photos".to_string(), "/mnt/photos".to_string()),
            ("sftp://me@box/srv".to_string(), "/home/me/box".to_string()),
        ]
    );
    assert_eq!(
        gvfs_url("smb-share:server=nas,share=photos,user=me").as_deref(),
        Some("smb://me@nas/photos")
    );
    assert_eq!(
        gvfs_url("nfs:host=nas,prefix=%2Fexport%2Fmedia").as_deref(),
        Some("nfs://nas/export/media")
    );
    assert_eq!(
        gvfs_url("dav:host=cloud,ssl=true,prefix=%2Fdav").as_deref(),
        Some("https://cloud/dav")
    );
    assert_eq!(
        gvfs_url("ftp:host=box,port=2121").as_deref(),
        Some("ftp://box:2121")
    );
    assert_eq!(gvfs_url("mtp:host=Phone"), None);
    assert_eq!(applescript_text(r#"a"b\c"#), r#"a\"b\\c"#);
    assert_eq!(
        file_uri(Path::new("/home/me/A b,c/é.txt")),
        "file:///home/me/A%20b%2Cc/%C3%A9.txt"
    );
    assert_eq!(powershell_text("it's"), "it''s");
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn reads_mounts() {
    let text = "/dev/sdb1 /media/me/MY\\040STICK vfat rw 0 0\nproc /proc proc rw 0 0\n";
    assert_eq!(
        mounts(text)[0],
        ("/dev/sdb1".to_string(), "/media/me/MY STICK".to_string())
    );
}

#[test]
fn typed_shorthand_is_filled_in_on_each_system() {
    let var = |n: &str| match n {
        "HOME" => Some("/Users/me".to_string()),
        "USERPROFILE" => Some(r"C:\Users\me".to_string()),
        "P" => Some("pics".to_string()),
        _ => None,
    };
    let unix = |t: &str| expand_with(t, false, Some(Path::new("/Users/me")), var);
    assert_eq!(unix("~"), "/Users/me");
    assert_eq!(unix("~/Downloads"), "/Users/me/Downloads");
    assert_eq!(unix("$HOME/a"), "/Users/me/a");
    assert_eq!(unix("${HOME}/a/$P/b"), "/Users/me/a/pics/b");
    // Not set, not a name, or someone else's home: as typed.
    assert_eq!(unix("$NOPE/a"), "$NOPE/a");
    assert_eq!(unix("a$/b ${x"), "a$/b ${x");
    assert_eq!(unix("~bob/a"), "~bob/a");
    assert_eq!(unix("a/~"), "a/~");
    // %…% means nothing here.
    assert_eq!(unix("/a/%P%"), "/a/%P%");

    let win = |t: &str| expand_with(t, true, Some(Path::new(r"C:\Users\me")), var);
    assert_eq!(win("~"), "/C:/Users/me");
    assert_eq!(win(r"~\Downloads"), "/C:/Users/me/Downloads");
    assert_eq!(win("~/Downloads"), "/C:/Users/me/Downloads");
    assert_eq!(win(r"%USERPROFILE%\a\%P%"), "/C:/Users/me/a/pics");
    assert_eq!(win(r"%NOPE%\a"), "%NOPE%/a");
    assert_eq!(win("100% sure"), "100% sure");
    assert_eq!(win("$HOME"), "$HOME");
    // Relative: left for the app to put under the folder shown.
    assert_eq!(win(r"%P%\x"), "pics/x");
}

#[test]
fn paths_written_as_the_system_does_are_app_paths_with_nothing_expanded() {
    let unix = |t: &str| text_app_path_with(t, false);
    assert_eq!(unix("/Users/me/a.jpg"), "/Users/me/a.jpg");
    assert_eq!(unix("/a/$HOME/~/%P%"), "/a/$HOME/~/%P%");
    assert_eq!(unix(r"/a/b\c"), r"/a/b\c");
    assert_eq!(unix("~/Documents"), "~/Documents");
    assert_eq!(unix("$HOME/a"), "$HOME/a");
    assert_eq!(unix("a/b"), "a/b");

    let win = |t: &str| text_app_path_with(t, true);
    assert_eq!(win("/C:/Users/me/a.jpg"), "/C:/Users/me/a.jpg");
    assert_eq!(win(r"/C:\Users\me"), "/C:/Users/me");
    assert_eq!(win(r"C:\Users\me\a.jpg"), "/C:/Users/me/a.jpg");
    assert_eq!(
        win(r"C:\Users\me\$HOME ~ %P%.txt"),
        "/C:/Users/me/$HOME ~ %P%.txt"
    );
    assert_eq!(win("C:/Users/me"), "/C:/Users/me");
    assert_eq!(win(r"D:\"), "/D:");
    assert_eq!(win(r"\\nas\Photos\a.jpg"), "//nas/Photos/a.jpg");
    assert_eq!(win(r"%USERPROFILE%\a"), "%USERPROFILE%/a");
    // Not whole: refused later, not guessed at.
    assert_eq!(win(r"\Users\me"), r"\Users\me");
    assert_eq!(win(r"a\b"), "a/b");
}

/// One item of getattrlistbulk's answer as the manual lays it out: a file's name, kind, time,
/// flags and size, and a link marked to be asked for again.
#[test]
fn reads_a_bulk_listing_item() {
    let item = |kind: u32, flags: u32, with_size: bool, error: u32| {
        let mut e = vec![0u8; 4];
        // Returned: common (error, name, kind, time, flags), volume, folder, file, fork.
        e.extend(0x8004_0409u32.wrapping_add(0x2000_0000).to_ne_bytes());
        e.extend([0u8; 8]);
        e.extend(if with_size { 0x200u32 } else { 0 }.to_ne_bytes());
        e.extend([0u8; 4]);
        e.extend(error.to_ne_bytes());
        let name_at = e.len();
        e.extend([0u8; 8]);
        e.extend(kind.to_ne_bytes());
        e.extend(1_700_000_000i64.to_ne_bytes());
        e.extend(5i64.to_ne_bytes());
        e.extend(flags.to_ne_bytes());
        if with_size {
            e.extend(1234i64.to_ne_bytes());
        }
        let name = e.len();
        e.extend("Ünï.txt\0".as_bytes());
        e[name_at..name_at + 4].copy_from_slice(&((name - name_at) as i32).to_ne_bytes());
        e[name_at + 4..name_at + 8].copy_from_slice(&10u32.to_ne_bytes());
        let len = e.len() as u32;
        e[..4].copy_from_slice(&len.to_ne_bytes());
        e
    };
    let file = Listed {
        name: "Ünï.txt".into(),
        dir: false,
        size: 1234,
        mtime: 1_700_000_000,
        hidden: true,
        again: false,
    };
    assert_eq!(listed_one(&item(1, 0x8000, true, 0)), Some(file));
    let d = listed_one(&item(2, 0, false, 0)).unwrap();
    assert!(d.dir && d.size == 0 && !d.hidden && !d.again);
    assert!(listed_one(&item(5, 0, true, 0)).unwrap().again);
    assert!(listed_one(&item(1, 0, true, 13)).unwrap().again);
    // Cut short: nothing made up.
    assert_eq!(listed_one(&item(1, 0, true, 0)[..30]), None);
}

#[cfg(unix)]
#[test]
fn links_lead_to_their_targets() {
    let d = tempfile::tempdir().unwrap();
    let real = std::fs::canonicalize(d.path()).unwrap();
    std::fs::create_dir(real.join("sub")).unwrap();
    std::fs::write(real.join("a.txt"), "a").unwrap();
    std::os::unix::fs::symlink(real.join("sub"), real.join("folder link")).unwrap();
    std::os::unix::fs::symlink(real.join("a.txt"), real.join("file link")).unwrap();
    std::os::unix::fs::symlink(real.join("gone"), real.join("broken")).unwrap();
    let at = |n: &str| app_path(&real.join(n));
    assert_eq!(link_target(&at("folder link")), Some(at("sub")));
    assert_eq!(link_target(&at("file link")), Some(at("a.txt")));
    assert_eq!(link_target(&at("broken")), None);
    assert_eq!(link_target(&at("a.txt")), None);
    assert_eq!(link_target(&at("sub")), None);
}

#[test]
fn a_move_never_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let at = |n: &str| dir.path().join(n);
    let moves: &[fn(&Path, &Path) -> std::io::Result<()>] = &[
        move_no_replace,
        // What a disk that can't refuse gets.
        #[cfg(not(windows))]
        look_then_rename,
    ];
    for go in moves {
        std::fs::write(at("a"), b"a").unwrap();
        std::fs::write(at("b"), b"b").unwrap();
        std::fs::create_dir(at("empty")).unwrap();
        std::fs::create_dir(at("folder")).unwrap();
        for (from, to) in [("a", "b"), ("folder", "empty")] {
            let e = go(&at(from), &at(to)).unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists, "{e}");
            assert!(at(from).exists());
        }
        assert_eq!(std::fs::read(at("b")).unwrap(), b"b");
        #[cfg(unix)]
        {
            // A disk with no links (FAT) skips this.
            if std::os::unix::fs::symlink(at("nowhere"), at("link")).is_ok() {
                assert!(go(&at("a"), &at("link")).is_err(), "a broken link is taken");
                std::fs::remove_file(at("link")).unwrap();
            }
        }
        go(&at("a"), &at("c")).unwrap();
        assert_eq!(std::fs::read(at("c")).unwrap(), b"a");
        assert!(!at("a").exists());
        assert_eq!(
            go(&at("a"), &at("d")).unwrap_err().kind(),
            std::io::ErrorKind::NotFound
        );
        for f in ["b", "c"] {
            std::fs::remove_file(at(f)).unwrap();
        }
        for d in ["empty", "folder"] {
            std::fs::remove_dir(at(d)).unwrap();
        }
    }
}

#[test]
fn the_home_folder_is_shown_as_a_tilde() {
    let s = std::path::MAIN_SEPARATOR;
    let home = format!("{s}Users{s}me");
    let tilde = |p: &str| with_tilde(p, &home);
    assert_eq!(tilde(&home), "~");
    assert_eq!(tilde(&format!("{home}{s}a{s}b")), format!("~{s}a{s}b"));
    // Another person's, whose name starts the same.
    assert_eq!(tilde(&format!("{home}2{s}a")), format!("{home}2{s}a"));
    assert_eq!(tilde("a"), "a");
    let top = s.to_string();
    assert_eq!(with_tilde(&format!("{s}etc"), &top), format!("{s}etc"));
    // What's shown can be typed back.
    let real = app_path(&dirs::home_dir().unwrap().join("x"));
    assert_eq!(shown(&real), format!("~{s}x"));
    assert_eq!(expand(&shown(&real)), real);
}
