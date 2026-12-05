// Writes one shell link with the direct MS-SHLLINK writer, so Windows itself
// can be asked to read it back:
//
//   cargo run -p nui-shell --example lnk_probe -- <target.exe> <out.lnk>
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 2 {
        panic!("usage: lnk_probe <target> <out.lnk>");
    }
    let target = PathBuf::from(&args[0]);
    let working = target.parent().unwrap().to_path_buf();
    nui_shell::registration::probe_write_shortcut(&target, &working, PathBuf::from(&args[1]));
    println!("written {}", args[1]);
}
