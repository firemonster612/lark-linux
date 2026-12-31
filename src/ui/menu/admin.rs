use std::path::PathBuf;

pub(super) fn installed() -> bool {
    let extra = std::env::var_os("QT_PLUGIN_PATH");
    let paths = extra.iter().flat_map(std::env::split_paths).chain(
        [
            "/usr/lib64/qt6/plugins",
            "/usr/lib/qt6/plugins",
            "/usr/lib/x86_64-linux-gnu/qt6/plugins",
            "/usr/lib/aarch64-linux-gnu/qt6/plugins",
            "/usr/local/lib/qt6/plugins",
        ]
        .into_iter()
        .map(PathBuf::from),
    );
    paths.into_iter().any(|base| {
        [
            "kf6/kio/admin.so",
            "kf6/kio/kio_admin.so",
            "dolphin/kfileitemaction/kio-admin.so",
            "dolphin/kfileitemaction/kioadmin.so",
            "kf6/kfileitemaction/kio-admin.so",
            "kf6/kfileitemaction/kioadmin.so",
        ]
        .iter()
        .any(|plugin| base.join(plugin).is_file())
    })
}
