use anyhow::{bail, Result};

pub struct Warning {
    pub name: &'static str,
    pub gnu: &'static str,
    pub msvc: &'static [u32],
    pub cxx_only: bool,
}

const fn warning(name: &'static str, gnu: &'static str, msvc: &'static [u32], cxx_only: bool) -> Warning {
    Warning { name, gnu, msvc, cxx_only }
}

pub const ALL: &str = "all";

pub const WARNINGS: &[Warning] = &[
    warning("shadow", "shadow", &[4456, 4457, 4458, 4459], false),
    warning("unused-variable", "unused-variable", &[4101, 4189], false),
    warning("unused-parameter", "unused-parameter", &[4100], false),
    warning("unused-function", "unused-function", &[4505], false),
    warning("return-type", "return-type", &[4715, 4716], false),
    warning("format", "format", &[4477], false),
    warning("conversion", "conversion", &[4244, 4267], false),
    warning("sign-compare", "sign-compare", &[4018, 4389], false),
    warning("uninitialized", "uninitialized", &[4700, 4701], false),
    warning("switch", "switch", &[4061, 4062], false),
    warning("implicit-fallthrough", "implicit-fallthrough", &[5262], false),
    warning("unreachable-code", "unreachable-code", &[4702], false),
    warning("parentheses", "parentheses", &[4554], false),
    warning("deprecated", "deprecated-declarations", &[4996], false),
    warning("missing-field-initializers", "missing-field-initializers", &[], false),
    warning("reorder", "reorder", &[5038], true),
    warning("non-virtual-dtor", "non-virtual-dtor", &[4265], true),
    warning("overloaded-virtual", "overloaded-virtual", &[], true),
];

pub fn find(name: &str) -> Option<&'static Warning> {
    WARNINGS.iter().find(|warning| warning.name == name)
}

pub fn validate(names: &[String], setting: &str, allow_all: bool) -> Result<()> {
    for name in names {
        if (allow_all && name == ALL) || find(name).is_some() {
            continue;
        }
        let known: Vec<&str> = WARNINGS.iter().map(|warning| warning.name).collect();
        let all = if allow_all { "all, " } else { "" };
        bail!("`{name}` in {setting} is not a warning kiln knows, use {all}{}", known.join(", "));
    }
    Ok(())
}

pub struct Flags {
    pub msvc: Vec<String>,
    pub gnu: Vec<String>,
    pub gnu_cxx: Vec<String>,
}

pub fn flags(as_errors: &[String], disabled: &[String]) -> Flags {
    let mut flags = Flags { msvc: Vec::new(), gnu: Vec::new(), gnu_cxx: Vec::new() };
    for name in as_errors {
        if name == ALL {
            flags.msvc.push("/WX".to_owned());
            flags.gnu.push("-Werror".to_owned());
            continue;
        }
        let Some(warning) = find(name) else { continue };
        for number in warning.msvc {
            flags.msvc.push(format!("/w1{number}"));
            flags.msvc.push(format!("/we{number}"));
        }
        let gnu = if warning.cxx_only { &mut flags.gnu_cxx } else { &mut flags.gnu };
        gnu.push(format!("-W{}", warning.gnu));
        gnu.push(format!("-Werror={}", warning.gnu));
    }
    for name in disabled {
        let Some(warning) = find(name) else { continue };
        for number in warning.msvc {
            flags.msvc.push(format!("/wd{number}"));
        }
        let gnu = if warning.cxx_only { &mut flags.gnu_cxx } else { &mut flags.gnu };
        gnu.push(format!("-Wno-{}", warning.gnu));
    }
    flags
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_names_for_each_compiler() {
        let flags = flags(&["shadow".to_owned(), "reorder".to_owned()], &["unused-parameter".to_owned()]);
        assert!(flags.msvc.contains(&"/we4456".to_owned()) && flags.msvc.contains(&"/wd4100".to_owned()));
        assert!(flags.gnu.contains(&"-Werror=shadow".to_owned()) && flags.gnu.contains(&"-Wno-unused-parameter".to_owned()));
        assert_eq!(flags.gnu_cxx, ["-Wreorder", "-Werror=reorder"]);
        let everything = super::flags(&[ALL.to_owned()], &[]);
        assert_eq!(everything.msvc, ["/WX"]);
        assert!(validate(&["shadow".to_owned(), "nope".to_owned()], "warnings-as-errors", true).is_err());
        assert!(validate(&[ALL.to_owned()], "disabled-warnings", false).is_err());
    }
}
