use std::io::IsTerminal;

fn use_color() -> bool {
    std::io::stderr().is_terminal() && std::env::var_os("NO_COLOR").is_none()
}

fn paint(text: &str, ansi: &str) -> String {
    if use_color() {
        format!("\x1b[{ansi}m{text}\x1b[0m")
    } else {
        text.to_owned()
    }
}

pub fn status(verb: &str, message: &str) {
    eprintln!("{} {message}", paint(&format!("{verb:>12}"), "1;32"));
}

pub fn warn(message: &str) {
    eprintln!("{} {message}", paint("warning:", "1;33"));
}

pub fn error(message: &str) {
    eprintln!("{} {message}", paint("error:", "1;31"));
}
