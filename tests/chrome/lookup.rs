use std::path::{Path, PathBuf};

use metator::chrome::lookup::{Found, Sources, candidates, find_with};

fn p(s: &str) -> PathBuf {
    PathBuf::from(s)
}

fn dirs(s: &Sources) -> Vec<PathBuf> {
    candidates(s).into_iter().map(|c| c.dir).collect()
}

#[test]
fn the_places_are_the_sessions_in_its_order() {
    let s = Sources {
        flag: Some(p("/flag")),
        metator_scenes: Some(p("/metator")),
        victi_scenes: Some(p("/victi")),
        exe: Some(p("/opt/victi/bin/metator")),
        data_home: Some(p("/home/u/.data")),
        home: Some(p("/home/u")),
        data_dirs: Some("/a/share:/b/share".into()),
    };
    assert_eq!(
        dirs(&s),
        [
            p("/flag"),
            p("/metator"),
            p("/victi"),
            p("/opt/victi/share/victi/scenes"),
            p("/home/u/.data/victi/scenes"),
            p("/a/share/victi/scenes"),
            p("/b/share/victi/scenes"),
        ]
    );
}

#[test]
fn without_the_environment_the_usual_folders() {
    let s = Sources {
        exe: Some(p("/home/u/src/metator/target/debug/metator")),
        home: Some(p("/home/u")),
        ..Sources::default()
    };
    // A binary that is not in a bin/ folder names no prefix.
    assert_eq!(
        dirs(&s),
        [
            p("/home/u/.local/share/victi/scenes"),
            p("/usr/local/share/victi/scenes"),
            p("/usr/share/victi/scenes"),
        ]
    );
    // An installed one does; /usr/bin gives /usr/share once.
    let s = Sources {
        exe: Some(p("/usr/bin/metator")),
        ..Sources::default()
    };
    assert_eq!(
        dirs(&s),
        [p("/usr/share/victi/scenes"), p("/usr/local/share/victi/scenes")]
    );
}

#[test]
fn the_first_folder_with_the_frame_scene_wins() {
    let s = Sources {
        victi_scenes: Some(p("/empty")),
        exe: Some(p("/opt/victi/bin/metator")),
        data_dirs: Some("/usr/share".into()),
        ..Sources::default()
    };
    let has =
        |f: &Path| f == Path::new("/opt/victi/share/victi/scenes/wm/frame/frame.scn") || f.starts_with("/usr/share");
    match find_with(&s, has) {
        Found::At(c) => {
            assert_eq!(c.dir, p("/opt/victi/share/victi/scenes"));
            assert_eq!(c.from, "next to the binary");
        }
        other => panic!("{other:?}"),
    }
    // Nothing anywhere: every place is said.
    match find_with(&s, |_| false) {
        Found::Nowhere(all) => assert_eq!(all.len(), 3),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_folder_named_explicitly_is_taken_or_reported() {
    let s = Sources {
        flag: Some(p("/mine")),
        victi_scenes: Some(p("/victi")),
        ..Sources::default()
    };
    // --scenes without the frame scene: not passed over silently.
    match find_with(&s, |f| f.starts_with("/victi")) {
        Found::Incomplete(c) => assert_eq!((c.dir, c.from), (p("/mine"), "--scenes")),
        other => panic!("{other:?}"),
    }
}
