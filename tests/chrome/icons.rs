use std::path::PathBuf;

use metator::chrome::icons::{Finder, IconImage, best, from_argb8888, letter, write_png};

#[test]
fn the_letter_is_the_app_ids_last_part() {
    assert_eq!(letter("org.kde.dolphin", "data"), "D");
    assert_eq!(letter("foot", ""), "F");
    assert_eq!(letter("", "über"), "Ü");
    assert_eq!(letter("org.gnome.", "x"), "G", "an empty last part is skipped");
    assert_eq!(letter("", ""), "");
}

#[test]
fn pixels_are_unpremultiplied() {
    // One pixel: blue 0x40, green 0x20, red 0x10 at alpha 0x80 (premultiplied).
    let rgba = from_argb8888(1, &[0x40, 0x20, 0x10, 0x80]).unwrap();
    assert_eq!(rgba, [0x20, 0x40, 0x80, 0x80]);
    // Transparent stays transparent; too few bytes is refused.
    assert_eq!(from_argb8888(1, &[9, 9, 9, 0]).unwrap(), [0, 0, 0, 0]);
    assert!(from_argb8888(2, &[0; 4]).is_none());
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("metator-icons-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn the_largest_picture_is_written_as_a_png() {
    let small = IconImage {
        size: 1,
        scale: 1,
        rgba: vec![255, 0, 0, 255],
    };
    let large = IconImage {
        size: 2,
        scale: 1,
        rgba: [0, 255, 0, 255].repeat(4),
    };
    let images = [small, large.clone()];
    assert_eq!(best(&images), Some(&large));
    let dir = scratch("png");
    let path = dir.join("w.png");
    write_png(&path, &large).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[1..4], b"PNG");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_app_ids_icon_comes_from_its_desktop_entry() {
    let dir = scratch("entries");
    // scaena's lookup reads the environment (and the system's icon themes
    // besides): names that only this folder has (no other test of this
    // binary looks icons up).
    // SAFETY: no other thread of this test binary reads these variables.
    unsafe {
        std::env::set_var("XDG_DATA_HOME", &dir);
        std::env::set_var("XDG_DATA_DIRS", &dir);
        std::env::set_var("XDG_CONFIG_HOME", dir.join("config"));
        std::env::set_var("HOME", &dir);
    }
    let apps = dir.join("applications");
    std::fs::create_dir_all(&apps).unwrap();
    std::fs::write(
        apps.join("org.example.MetatorFiles.desktop"),
        "[Desktop Entry]\nName=Files\nIcon=metator-test-files\n",
    )
    .unwrap();
    std::fs::write(
        apps.join("metator-test-browser.desktop"),
        "[Desktop Entry]\nIcon=metator-test-browser\nStartupWMClass=MetatorTestNavigator\n\
         [Desktop Action new]\nIcon=other\n",
    )
    .unwrap();
    let icons = dir.join("icons/hicolor/48x48/apps");
    std::fs::create_dir_all(&icons).unwrap();
    for name in ["metator-test-thing", "metator-test-files", "metator-test-browser"] {
        std::fs::write(icons.join(format!("{name}.png")), "").unwrap();
    }
    let file = |name: &str| Some(icons.join(format!("{name}.png")).to_string_lossy().into_owned());
    let mut finder = Finder::new();
    assert_eq!(finder.for_app("org.example.MetatorFiles"), file("metator-test-files"));
    assert_eq!(
        finder.for_app("MetatorTestNavigator"),
        file("metator-test-browser"),
        "by StartupWMClass"
    );
    assert_eq!(
        finder.for_app("metator-test-thing"),
        file("metator-test-thing"),
        "an icon of the theme by that name"
    );
    assert_eq!(finder.for_app("metator-test-nothing"), None);
    assert_eq!(finder.for_app(""), None);
    // A name a window gives is shown only if a theme has it.
    assert_eq!(finder.icon("metator-test-thing"), file("metator-test-thing"));
    assert_eq!(finder.icon("metator-test-longfoot"), None);
    assert_eq!(finder.icon(""), None);

    // In the background (as metator runs it): a name asked for the first
    // time is not waited for; the answer wakes the caller, who asks again.
    let (tx, rx) = std::sync::mpsc::channel();
    let mut finder = Finder::in_background(move || {
        let _ = tx.send(());
    });
    assert_eq!(finder.for_app("org.example.MetatorFiles"), None, "not waited for");
    rx.recv_timeout(std::time::Duration::from_secs(10)).expect("an answer");
    assert_eq!(finder.for_app("org.example.MetatorFiles"), file("metator-test-files"));
    assert_eq!(finder.icon("metator-test-longfoot"), None);
    rx.recv_timeout(std::time::Duration::from_secs(10)).expect("an answer");
    assert_eq!(finder.icon("metator-test-longfoot"), None, "not found: the letter");
    let _ = std::fs::remove_dir_all(&dir);
}
