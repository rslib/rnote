use std::path::PathBuf;

fn main() {
    let data = PathBuf::from(std::env::var_os("RNOTE_DATA_DIR").expect("missing test data root"));
    assert!(
        data.is_absolute() && data.is_dir(),
        "missing test data root"
    );
    rnote_engine::daemon::start(Some(&data));
}
