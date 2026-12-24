use crate::test_support::{assert_nothing_staged, run, setup, text};

fn pattern_all(find: &str, with: &str) -> String {
    format!(
        "replace(\n    files=[\"f.txt\"],\n    find=r\"\"\"{find}\"\"\",\n    new=r\"\"\"{with}\"\"\",\n)\n"
    )
}

#[test]
fn two_dollars_write_one_and_a_lone_dollar_is_text() {
    let (mut workspace, _) = setup(&[("f.txt", "run HOME\n")]);
    let response = run(&mut workspace, &pattern_all("HOME", "$$HOME/$/$$"));
    assert_eq!(response.exit_code, 0, "{}", response.output);
    assert_eq!(text(&workspace, "f.txt"), "run $HOME/$/$\n");
}

#[test]
fn pattern_refuses_a_reference_that_names_no_group() {
    let cases = [
        ("foo", "$HOME"),
        ("foo", "${{ env.MAP }}"),
        ("foo", "${(@k)map}"),
        ("(foo)", "$1name"),
        ("(foo)", "$name"),
        ("(?P<word>foo)", "$wrod"),
        ("foo", "$5"),
        ("(foo)", "$12x"),
        ("(foo)", "$10"),
        ("foo", "${1}"),
        ("foo", "$1x"),
    ];
    for (find, with) in cases {
        let (mut workspace, _) = setup(&[("f.txt", "foo\n")]);
        let response = run(&mut workspace, &pattern_all(find, with));
        assert_eq!(response.exit_code, 3, "{find} {with}: {}", response.output);
        assert!(
            response.output.starts_with(
                "error: the replacement uses a group that the pattern does not define"
            ),
            "{find} {with}: {}",
            response.output
        );
        assert_nothing_staged(&workspace);
        assert_eq!(text(&workspace, "f.txt"), "foo\n", "{find} {with}");
    }
}
