//! Where a path really lands, and whether it reaches git's own metadata, for writes that must
//! stay inside a project and out of its `.git`.

#[cfg(test)]
mod tests {

    #[cfg(windows)]
    #[test]
    fn resolved_windows_prefixes_preserve_component_boundaries() {
        for root in [r"C:\project", r"\\?\C:\project"] {
            for file in [r"C:\project\cache\file.json", r"\\?\C:\project\cache\file.json"] {
                assert_eq!(strip_real_prefix(Path::new(file), Path::new(root)), Some(Path::new(r"cache\file.json")));
            }
            for outside in [
                r"\\?\C:\project-other\file.json",
                r"\\?\C:\Project\file.json",
                r"\\?\C:\project.\file.json",
                r"\\?\D:\project\file.json",
            ] {
                assert!(strip_real_prefix(Path::new(outside), Path::new(root)).is_none(), "{outside}");
            }
        }
        for root in [r"\\server\share\project", r"\\?\UNC\server\share\project"] {
            for file in [r"\\server\share\project\file.json", r"\\?\UNC\server\share\project\file.json"] {
                assert_eq!(strip_real_prefix(Path::new(file), Path::new(root)), Some(Path::new("file.json")));
            }
            for outside in [
                r"\\?\UNC\other\share\project\file.json",
                r"\\?\UNC\server\other\project\file.json",
                r"\\?\UNC\server\share\project-other\file.json",
            ] {
                assert!(strip_real_prefix(Path::new(outside), Path::new(root)).is_none(), "{outside}");
            }
        }
    }
}
