use pokebrute::{
    game,
    session::{self, Session},
};
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
#[ignore = "Requires the private Yellow fixtures under .local/fixtures/yellow"]
fn sixteen_sessions_have_independent_files_and_exclusive_writers() {
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".local/fixtures/yellow");
    let rom_path = fixtures.join("yellow.gb");
    let save_path = fixtures.join("progress.sav");
    let original_rom = fs::read(&rom_path).unwrap();
    let original_save = fs::read(&save_path).unwrap();
    let temp_root = fs::canonicalize(std::env::temp_dir()).unwrap();
    let scratch = temp_root.join(format!(
        "pokebrute-isolation-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::create_dir(&scratch).unwrap();
    let directories: Vec<_> = (0..16)
        .map(|_| session::prepare(&rom_path, Some(&save_path), &scratch).unwrap())
        .collect();
    let mut owners: Vec<_> = directories
        .iter()
        .map(|directory| Session::open(directory).unwrap())
        .collect();
    for directory in &directories {
        assert!(Session::open(directory).is_err());
    }
    let exported = owners[0].export(&original_save).unwrap();
    assert_eq!(fs::read(exported).unwrap(), original_save);
    for owner in &owners {
        assert_eq!(game::sha256(&owner.save), game::sha256(&original_save));
    }
    let alternative = fs::read(fixtures.join("early.sav")).unwrap();
    owners[0].persist(&alternative).unwrap();
    drop(owners);
    for (index, directory) in directories.iter().enumerate() {
        let reopened = Session::open(directory).unwrap();
        assert_eq!(
            reopened.save,
            if index == 0 {
                &alternative
            } else {
                &original_save
            }
            .to_vec()
        );
    }
    assert_eq!(fs::read(&rom_path).unwrap(), original_rom);
    assert_eq!(fs::read(&save_path).unwrap(), original_save);
    // Remove only this test's new, canonical child of the system temp directory.
    let resolved = fs::canonicalize(&scratch).unwrap();
    assert_eq!(resolved.parent(), Some(temp_root.as_path()));
    assert_eq!(resolved.file_name(), scratch.file_name());
    fs::remove_dir_all(resolved).unwrap();
}
