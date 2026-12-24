use super::*;

/// The listing git prints for one setting of the repository.
fn listed(scope: &str, name: &str, value: &str) -> Vec<u8> {
    format!("{scope}\0{name}\n{value}\0").into_bytes()
}

#[test]
fn every_setting_that_names_a_program_is_found() {
    for (name, value) in [
        ("core.askpass", "x"),
        ("core.alternaterefscommand", "x"),
        ("core.editor", "x"),
        ("core.gitproxy", "x"),
        ("core.pager", "x"),
        ("core.sshcommand", "x"),
        ("credential.helper", "x"),
        ("credential.https://a.b.helper", "!x"),
        ("diff.external", "x"),
        ("diff.A b.c.command", "x"),
        ("diff.A.textconv", "x"),
        ("filter.A.clean", "x"),
        ("filter.A.process", "x"),
        ("filter.A.smudge", "x"),
        ("gc.recentobjectshook", "x"),
        ("gpg.program", "x"),
        ("gpg.ssh.defaultkeycommand", "x"),
        ("gpg.ssh.program", "x"),
        ("hook.A.command", "x"),
        ("hook.A.event", "post-commit"),
        ("include.path", "x"),
        ("includeif.gitdir:/.path", "x"),
        ("interactive.difffilter", "x"),
        ("merge.A.driver", "x"),
        ("mergetool.A.cmd", "x"),
        ("pager.log", "x"),
        ("remote.A.receivepack", "x"),
        ("remote.A.uploadpack", "x"),
        ("remote.A.url", "ext::x"),
        ("remote.A.vcs", "x"),
        ("sequence.editor", "x"),
        ("submodule.A.update", "!x"),
        ("tar.A.command", "x"),
        ("trailer.A.cmd", "x"),
        ("uploadpack.packobjectshook", "x"),
    ] {
        for scope in REPOSITORY_SCOPES {
            assert_eq!(
                program_setting(&listed(scope, name, value)),
                Some(ProgramSetting::Program(name.to_owned())),
                "{scope} {name}"
            );
        }
        for scope in ["system", "global", "command"] {
            assert_eq!(program_setting(&listed(scope, name, value)), None, "{name}");
        }
    }
}

#[test]
fn git_lfs_has_its_own_answer() {
    for name in [
        "filter.lfs.smudge",
        "filter.lfs.required",
        "lfs.https://a.b.access",
    ] {
        assert_eq!(
            program_setting(&listed("local", name, "true")),
            Some(ProgramSetting::Lfs(name.to_owned()))
        );
    }
}

#[test]
fn a_value_cannot_hide_a_later_setting() {
    let mut listing = listed("local", "user.name", "a\nlocal\nfilter");
    listing.extend(b"local\0core.bare\0");
    listing.extend(listed("local", "filter.\u{1b}[2J.clean", "x"));
    let Some(ProgramSetting::Program(shown)) = program_setting(&listing) else {
        panic!("not found");
    };
    assert_eq!(shown, "filter.\\u{1b}[2J.clean", "no control characters");
}
