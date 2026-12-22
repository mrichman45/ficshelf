//! Scripts inside forms. They run in a separate, short-lived process with no way to reach files or the network,
//! so a hostile or broken one can at worst be stopped.
use anyhow::{anyhow, bail, Result};
use boa_engine::{Context, Source};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct Field {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub value: String,
    /// What "reset" goes back to
    pub start: String,
    /// What it was before, if it has just been changed
    pub was: Option<String>,
    pub calc: Option<String>,
    pub format: Option<String>,
    pub check: Option<String>,
}
#[derive(Serialize, Deserialize, Default)]
pub struct Input {
    pub fields: Vec<Field>,
    /// Scripts for the whole document, run first
    pub shared: Vec<String>,
    /// Names of calculated fields in order
    pub order: Vec<String>,
    /// A button that was pressed: its name and script
    pub press: Option<(String, String)>,
}
#[derive(Serialize, Deserialize, Default, Debug)]
pub struct Output {
    pub set: BTreeMap<String, String>,
    /// How a value should look, where that differs from the value
    pub show: BTreeMap<String, String>,
    pub hide: BTreeMap<String, bool>,
    pub lock: BTreeMap<String, bool>,
    pub say: Vec<String>,
}

pub fn eval(i: &Input) -> Result<Output> {
    let mut c = Context::default();
    c.runtime_limits_mut().set_loop_iteration_limit(5_000_000);
    c.runtime_limits_mut().set_recursion_limit(400);
    let run = |c: &mut Context, s: &str| c.eval(Source::from_bytes(s.as_bytes())).map_err(|e| anyhow!("{e}"));
    run(&mut c, &format!("var IN = {};", serde_json::to_string(i)?))?;
    run(&mut c, include_str!("../assets/form.js"))?;
    // One script failing doesn't stop the others, as in other PDF apps.
    for s in &i.shared {
        let _ = run(&mut c, s);
    }
    let q = |s: &str| serde_json::to_string(s).unwrap();
    let body = |s: &str| format!("(function () {{ {s}\n}}).call($doc);");
    for f in i.fields.iter().filter(|f| f.was.is_some()) {
        if let Some(s) = &f.check {
            run(&mut c, &format!("$event({}, 'Validate', $F[{}].value);", q(&f.name), q(&f.name)))?;
            let _ = run(&mut c, &body(s));
            run(&mut c, &format!("getField({}).value = event.rc ? event.value : {};", q(&f.name), q(f.was.as_deref().unwrap_or(""))))?;
        }
    }
    if let Some((n, s)) = &i.press {
        run(&mut c, &format!("$event({}, 'Mouse Up', '');", q(n)))?;
        let _ = run(&mut c, &body(s));
    }
    for n in &i.order {
        let Some(s) = i.fields.iter().find(|f| f.name == *n).and_then(|f| f.calc.as_ref()) else { continue };
        run(&mut c, &format!("$event({}, 'Calculate', $F[{}].value);", q(n), q(n)))?;
        if run(&mut c, &body(s)).is_ok() {
            run(&mut c, &format!("if (event.rc) getField({}).value = typeof event.value === 'number' && !isFinite(event.value) ? '' : event.value;", q(n)))?;
        }
    }
    run(&mut c, "var $show = {};")?;
    for f in &i.fields {
        if let Some(s) = &f.format {
            run(&mut c, &format!("$event({}, 'Format', $F[{}].value);", q(&f.name), q(&f.name)))?;
            if run(&mut c, &body(s)).is_ok() {
                run(&mut c, &format!("$show[{}] = String(event.value);", q(&f.name)))?;
            }
        }
    }
    let v = run(&mut c, "JSON.stringify({ set: $set, show: $show, hide: $hide, lock: $ro, say: $say })")?;
    let s = v.as_string().map(|s| s.to_std_string_escaped()).ok_or_else(|| anyhow!("no answer"))?;
    Ok(serde_json::from_str(&s)?)
}
/// The other side of `run`
pub fn child() -> i32 {
    let r = serde_json::from_reader::<_, Input>(std::io::stdin().lock()).map_err(Into::into).and_then(|i| {
        // Deeply nested scripts need more room than the main thread has on Windows.
        std::thread::Builder::new().stack_size(64 << 20).spawn(move || eval(&i))?.join().unwrap_or_else(|_| Err(anyhow!("failed")))
    });
    match r {
        Ok(o) => {
            println!("{}", serde_json::to_string(&o).unwrap());
            0
        }
        Err(_) => 1,
    }
}
pub fn run(i: &Input) -> Result<Output> {
    if cfg!(test) {
        return eval(i);
    }
    use std::io::{Read, Write};
    use std::process::Stdio;
    let mut c = std::process::Command::new(crate::ui::this_app()?);
    c.arg("--script").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    let mut p = c.spawn()?;
    p.stdin.take().unwrap().write_all(&serde_json::to_vec(i)?)?;
    let mut out = p.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut v = vec![];
        let _ = out.by_ref().take(16 << 20).read_to_end(&mut v);
        let _ = tx.send(v);
    });
    let v = rx.recv_timeout(std::time::Duration::from_secs(3));
    let _ = p.kill();
    let _ = p.wait();
    let Ok(v) = v else { bail!("A script in this form took too long and was stopped.") };
    serde_json::from_slice(&v).map_err(|_| anyhow!("A script in this form didn’t work."))
}
