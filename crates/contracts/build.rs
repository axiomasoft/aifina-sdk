//! Check the SDK source release independently of the frozen contract fixtures.
use std::{error::Error, fs};

fn main() -> Result<(), Box<dyn Error>> {
    let read = |file: &str| -> Result<toml::Value, Box<dyn Error>> {
        println!("cargo::rerun-if-changed=../../{file}");
        Ok(toml::from_str(&fs::read_to_string(format!(
            "../../{file}"
        ))?)?)
    };
    let versions = read("versions.toml")?;
    let upstream = &versions["upstream_erp_sdk"];
    let remote = upstream["repository"]
        .as_str()
        .ok_or("missing ERP repository")?;
    let rev = upstream["rev"].as_str().ok_or("missing ERP pin")?;
    let workspace = read("Cargo.toml")?;
    for (name, dep) in workspace["workspace"]["dependencies"]
        .as_table()
        .ok_or("missing dependencies")?
    {
        if name.starts_with("erp-sdk-")
            && (dep.get("git").and_then(toml::Value::as_str) != Some(remote)
                || dep.get("rev").and_then(toml::Value::as_str) != Some(rev))
        {
            return Err(format!("{name} differs from versions.toml").into());
        }
    }
    let source = format!("git+{remote}?rev={rev}#{rev}");
    let lock = read("Cargo.lock")?;
    let mut found = false;
    for package in lock["package"].as_array().ok_or("invalid lockfile")? {
        let name = package["name"].as_str().ok_or("no package name")?;
        if name.starts_with("erp-sdk-") {
            if package.get("source").and_then(toml::Value::as_str) != Some(&source)
                || package["version"] != upstream["crate_version"]
            {
                return Err(format!("{name} lockfile drift from versions.toml").into());
            }
            found = true;
        }
    }
    if !found {
        return Err("missing ERP packages".into());
    }
    println!("cargo::rustc-env=ERP_SDK_REV={rev}");
    Ok(())
}
