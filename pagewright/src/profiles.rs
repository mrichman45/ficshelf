//! Named option sets for each tool, kept in the settings folder. Passwords are never saved.
use crate::tools::{Opt, Tool};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub type Opts = BTreeMap<String, String>;
pub type Profile = (String, Opts);

fn file() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("pagewright").join("profiles.json")
}
fn all() -> Result<BTreeMap<String, Vec<Profile>>, String> {
    match std::fs::read(file()) {
        Ok(d) => serde_json::from_slice(&d).map_err(|e| format!("Your saved profiles could not be read ({e}). The file is {}", file().display())),
        Err(_) => Ok(BTreeMap::new()),
    }
}
pub fn load(tool: &str) -> Vec<Profile> {
    all().ok().and_then(|mut a| a.remove(tool)).unwrap_or_default()
}
/// Settings worth keeping: everything the tool offers except secrets.
pub fn keep(t: &Tool, o: &Opts) -> Opts {
    t.opts.iter().filter_map(|x| match x {
        Opt::Pass(..) => None,
        // Which pages belongs to one document, not to a saved style
        Opt::Text("pages", ..) => None,
        // An action may hold steps with passwords of their own.
        Opt::Steps(k) => {
            let v: Vec<(String, Opts)> = o.get(*k).and_then(|s| serde_json::from_str(s).ok())?;
            let v: Vec<(String, Opts)> = v.into_iter().map(|(id, o)| (id.clone(), crate::tools::find(&id).map(|t| keep(t, &o)).unwrap_or_default())).collect();
            Some((k.to_string(), serde_json::to_string(&v).ok()?))
        }
        Opt::Choice(k, ..) | Opt::Text(k, ..) | Opt::Num(k, ..) | Opt::File(k, ..) | Opt::Font(k, _) | Opt::Color(k, ..) | Opt::Folder(k, _) => o.get(*k).map(|v| (k.to_string(), v.clone())),
    }).collect()
}
/// Change one tool's list. Reads the file afresh, so two open windows do not undo each other.
pub fn change(tool: &str, f: impl FnOnce(&mut Vec<Profile>)) -> Result<Vec<Profile>, String> {
    let mut a = all()?;
    let list = a.entry(tool.into()).or_default();
    f(list);
    let out = list.clone();
    let p = file();
    std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
    let d = serde_json::to_vec_pretty(&a).map_err(|e| e.to_string())?;
    crate::tools::write_atomic(&p, &d).map_err(|e| crate::cli::explain(&e))?;
    Ok(out)
}
pub fn next_name(list: &[Profile]) -> String {
    (1..).map(|n| format!("Profile {n}")).find(|n| !list.iter().any(|p| p.0.eq_ignore_ascii_case(n))).unwrap()
}
