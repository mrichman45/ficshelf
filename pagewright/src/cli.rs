//! `pagewright tool <name> file... [--option value]`, and the hidden `--job` mode the
//! window uses so that a long or crashing job can never take the editor down with it.
use crate::tools::{self, Event};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::PathBuf;

#[derive(Serialize, Deserialize)]
pub struct Job {
    pub tool: String,
    pub files: Vec<PathBuf>,
    pub out: Option<PathBuf>,
    pub opts: BTreeMap<String, String>,
}
#[derive(Serialize, Deserialize, Debug)]
pub enum Msg {
    Progress(f64, String),
    Output(PathBuf),
    Note(String),
    Hit(PathBuf, usize, String),
    Error(String),
    Done,
}

pub fn explain(e: &anyhow::Error) -> String {
    let v: Vec<String> = e.chain().map(|c| c.to_string()).collect();
    v.join(": ")
}

pub fn job() -> i32 {
    let mut s = String::new();
    let send = |m: Msg| {
        let mut o = std::io::stdout().lock();
        let _ = writeln!(o, "{}", serde_json::to_string(&m).unwrap());
        let _ = o.flush();
    };
    let j: Job = match std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string()).and_then(|_| serde_json::from_str(&s).map_err(|e| e.to_string())) {
        Ok(j) => j,
        Err(e) => {
            send(Msg::Error(e));
            return 2;
        }
    };
    let r = tools::run(&j.tool, &j.files, j.out.as_deref(), &j.opts, &mut |e| {
        send(match e {
            Event::Progress(a, b) => Msg::Progress(a, b),
            Event::Output(p) => Msg::Output(p),
            Event::Note(n) => Msg::Note(n),
            Event::Hit(f, p, t) => Msg::Hit(f, p, t),
        })
    });
    match r {
        Ok(()) => send(Msg::Done),
        Err(e) => send(Msg::Error(explain(&e))),
    }
    0
}

pub fn help() {
    println!("Pagewright {}\n\n  pagewright [file.pdf ...]                      open the editor\n  pagewright tool <name> <files> [--out DIR] [--option value]\n  pagewright --test                              try every tool on sample files\n\nLocked files: add --password PASSWORD\n\nTools:", env!("CARGO_PKG_VERSION"));
    for t in tools::TOOLS.iter().filter(|t| t.group < 9) {
        let o: Vec<String> = t.opts.iter().map(|o| match o {
            tools::Opt::Choice(k, _, c) => format!("--{k} {}", c.iter().map(|x| format!("{:?}", x.0)).collect::<Vec<_>>().join("|").replace('"', if c.iter().any(|x| x.0.contains(' ')) { "\"" } else { "" })),
            tools::Opt::Text(k, ..) | tools::Opt::Num(k, ..) | tools::Opt::Pass(k, _) | tools::Opt::File(k, ..) | tools::Opt::Font(k, _) | tools::Opt::Color(k, ..) | tools::Opt::Folder(k, _) | tools::Opt::Steps(k) => format!("--{k}"),
        }).collect();
        println!("  {:<11} {:<36} {}", t.id, t.about, o.join(" "));
    }
}

pub fn tool(args: &[String]) -> i32 {
    let Some(id) = args.first() else {
        help();
        return 2;
    };
    let (mut files, mut out, mut opts) = (vec![], None, BTreeMap::new());
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.strip_prefix("--") {
            Some("") => files.extend(it.by_ref().map(PathBuf::from)),
            Some(k) => match it.next() {
                Some(v) if k == "out" => out = Some(PathBuf::from(v)),
                Some(v) => {
                    opts.insert(k.to_string(), v.clone());
                }
                None => {
                    eprintln!("--{k} needs a value");
                    return 2;
                }
            },
            None => files.push(PathBuf::from(a)),
        }
    }
    match tools::run(id, &files, out.as_deref(), &opts, &mut |e| match e {
        Event::Output(p) => println!("{}", p.display()),
        Event::Note(n) => eprintln!("{n}"),
        Event::Hit(f, p, t) => println!("{}, page {}: {t}", f.display(), p + 1),
        Event::Progress(..) => {}
    }) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Error: {}", explain(&e));
            crate::errlog::record("Error (command line)", &explain(&e));
            1
        }
    }
}
