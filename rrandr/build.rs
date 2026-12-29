use std::env::var;
use std::fs::{self, create_dir_all};
use std::io::ErrorKind;
use std::ops::Range;
use std::path::Path;
use std::process::Command;

use config::{Config, MarkdownTable};

fn main() {
    glib_build_tools::compile_resources(
        &["src/res"],
        "src/res/rrandr.gresource.xml",
        "rrandr.gresource",
    );
    println!("cargo::rustc-env=RRANDR_COPYRIGHT_NOTICE={}", copyright_notice());

    let po_dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace root exists")
        .join("target/po");
    let locale_dir = if var("PROFILE").as_deref() == Ok("debug") {
        gen_translation_template();
        gen_config();
        gen_readme();
        po_dir.to_str().expect("UTF-8 path").to_owned()
    } else {
        println!("cargo::rerun-if-env-changed=LOCALEDIR");
        var("LOCALEDIR").unwrap_or_else(|_| "/usr/share/locale".to_owned())
    };
    println!("cargo::rustc-env=RRANDR_LOCALE_DIR={locale_dir}");
    compile_translations(&po_dir);
    gen_desktop_entry();
}

fn compile_translations(po_dir: &Path) {
    println!("cargo::rerun-if-changed=po/LINGUAS");
    let pkg_name = env!("CARGO_PKG_NAME");
    for lang in read_list_file("po/LINGUAS") {
        println!("cargo::rerun-if-changed=po/{lang}.po");
        let out_dir = po_dir.join(&lang).join("LC_MESSAGES");
        create_dir_all(&out_dir).expect("create output directories");
        let mut compile_po = Command::new("msgfmt");
        compile_po
            .arg(format!("--output-file={}/{}.mo", out_dir.to_str().unwrap(), pkg_name))
            .arg(format!("po/{lang}.po"));
        check_cmd(&mut compile_po);
    }
}

fn gen_desktop_entry() {
    let mut entry = Path::new("src/res").join(env!("CARGO_PKG_NAME"));
    let mut gen_desktop = Command::new("msgfmt");
    gen_desktop.arg("--desktop");
    entry.set_extension("desktop");
    gen_desktop.arg(format!("--output-file={}", entry.to_str().unwrap()));
    entry.set_extension("desktop.in");
    println!("cargo::rerun-if-changed={}", entry.to_str().unwrap());
    gen_desktop.arg(format!("--template={}", entry.to_str().unwrap()));
    gen_desktop.args(["-d", "po"]);
    check_cmd(&mut gen_desktop);
}

fn copyright_notice() -> String {
    let from = 2024;
    let to = git_commit_year().or_else(source_date_epoch_year).unwrap_or(from);
    let years = if to > from { format!("{from}-{to}") } else { from.to_string() };
    format!("Copyright (C) {years} {}.", copyright_holder())
}

fn git_commit_year() -> Option<u32> {
    let out = Command::new("git")
        .args(["log", "-1", "--format=%cd", "--date=format:%Y"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    String::from_utf8(out.stdout).ok()?.trim().parse().ok()
}

fn source_date_epoch_year() -> Option<u32> {
    println!("cargo::rerun-if-env-changed=SOURCE_DATE_EPOCH");
    let secs: i64 = var("SOURCE_DATE_EPOCH").ok()?.parse().ok().filter(|&s| s >= 0)?;
    // Howard Hinnant's civil_from_days: convert Unix seconds to UTC Gregorian
    // year.
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    u32::try_from(y + i64::from(m <= 2)).ok()
}

fn copyright_holder() -> String {
    env!("CARGO_PKG_AUTHORS")
        .split(':')
        .next()
        .unwrap()
        .split('<')
        .next()
        .unwrap()
        .trim()
        .to_owned()
}

fn read_list_file(path: &str) -> Vec<String> {
    fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("failed to read {path}: {e}"))
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn gen_translation_template() {
    println!("cargo::rerun-if-changed=po/POTFILES.in");
    for file in read_list_file("po/POTFILES.in") {
        println!("cargo::rerun-if-changed={file}");
    }
    let pkg_name = env!("CARGO_PKG_NAME");
    let out = Path::new("po").join(format!("{pkg_name}.pot"));

    let mut gen_pot = Command::new("xgettext");
    gen_pot
        .arg("--from-code=UTF-8")
        .arg("--files-from=po/POTFILES.in")
        .arg(format!("--output={}", out.to_str().unwrap()))
        .args(["--add-comments", "--sort-by-file"])
        .args(["--copyright-holder", &copyright_holder()])
        .args(["--package-name", pkg_name])
        .args(["--package-version", env!("CARGO_PKG_VERSION")])
        .args(["--msgid-bugs-address", &(env!("CARGO_PKG_REPOSITORY").to_owned() + "/issues")]);
    check_cmd(&mut gen_pot);
}

fn check_cmd(cmd: &mut Command) {
    let prog = cmd.get_program().to_str().unwrap().to_owned();
    match cmd.status() {
        Ok(status) => {
            if !status.success() {
                panic!("{prog} failed to run, {status}")
            }
        }
        Err(error) => match error.kind() {
            ErrorKind::NotFound => panic!("{prog} not available"),
            _ => panic!("{prog} failed to run: {error}"),
        },
    }
}

fn gen_config() {
    let path = Path::new("src/res/rrandr.toml");
    let contents =
        toml::to_string(&Config::default()).expect("default config should serialize to TOML");
    if fs::read_to_string(path).ok().as_deref() != Some(contents.as_str()) {
        fs::write(path, contents).expect("should write default config");
    }
}

fn gen_readme() {
    let readme = Path::new("../README.md");
    if let Ok(mut contents) = fs::read_to_string(readme) {
        let types_changed =
            replace_mark("mark_config_types", &mut contents, &config::custom_types_markdown());
        let table_changed =
            replace_mark("mark_config", &mut contents, &Config::to_markdown_table("", 3));
        if types_changed || table_changed {
            fs::write(readme, contents).unwrap_or_else(|_| panic!("should write {:#?}", readme));
        }
    }
}

fn replace_mark(name: &str, contents: &mut String, replace_with: &str) -> bool {
    if let Some(range) = md_mark_range(name, contents) {
        let replace_with = format!("\n\n{}\n\n", replace_with.trim_end());
        if contents[range.clone()] != replace_with {
            contents.replace_range(range, &replace_with);
            return true;
        }
    }
    false
}

fn md_mark_range(name: &str, contents: &str) -> Option<Range<usize>> {
    let start_mark = md_mark(name);
    let end_mark = md_mark(&format!("/{name}"));
    let start = contents.find(&start_mark)? + start_mark.len();
    let end = start + contents[start..].find(&end_mark)?;
    Some(start..end)
}

fn md_mark(name: &str) -> String { format!("[//]: # (<{}>)", name) }
