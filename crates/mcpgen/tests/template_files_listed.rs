//! Every file under `templates/<lang>/` is embedded, and every embedded file exists: a template
//! added on disk but missing from the table would silently never render.

use std::collections::BTreeSet;
use std::path::Path;

use lighttrack_mcpgen::render::{template_files, Lang};

fn walk(root: &Path, dir: &Path, out: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).expect("readable") {
        let p = entry.expect("entry").path();
        if p.is_dir() {
            walk(root, &p, out);
        } else {
            let rel = p.strip_prefix(root).expect("under root");
            out.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

fn agree(lang: Lang, dir: &str) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("templates")
        .join(dir);
    let mut on_disk = BTreeSet::new();
    walk(&root, &root, &mut on_disk);
    let listed: BTreeSet<String> = template_files(lang)
        .iter()
        .map(|(p, _)| p.to_string())
        .collect();
    assert_eq!(on_disk, listed);
}

#[test]
fn the_typescript_template_directory_and_table_agree() {
    agree(Lang::TypeScript, "typescript");
}

#[test]
fn the_python_template_directory_and_table_agree() {
    agree(Lang::Python, "python");
}
