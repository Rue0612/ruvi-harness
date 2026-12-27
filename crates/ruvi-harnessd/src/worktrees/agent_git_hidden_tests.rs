//! Which files of a version are hidden.

use super::listed;

#[test]
fn takes_the_files_that_the_sandbox_masks() {
    let listing = b"100644 blob a1\t.env\0\
        100755 blob a2\tapi/.envrc.local\0\
        100644 blob a3\tpy/.env/lib/x\0\
        120000 blob a4\tpy/.env/link\0\
        100644 blob a5\tb\xff/.env\0\
        100644 blob a6\tshared/.env\0\
        120000 blob b1\tapi/.env\0\
        100644 blob b2\t.env.example\0\
        100644 blob b3\tapi/env\0\
        100644 blob a6\tshared/copy\0\
        160000 commit b4\tsub/.env\0";
    let files = listed(listing);
    let ids: Vec<&str> = files.ids.iter().map(String::as_str).collect();
    assert_eq!(ids, ["a1", "a2", "a3", "a4", "a5"]);
    let paths: Vec<&str> = files.paths.split_terminator('\0').collect();
    assert_eq!(
        paths,
        [
            ".env",
            "api/.envrc.local",
            "py/.env/lib/x",
            "py/.env/link",
            "shared/.env",
        ]
    );
    assert_eq!(listed(b""), super::HiddenFiles::default());
}
