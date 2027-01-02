//! Branches, tags and remotes.

use super::*;

/// Here and on two other places: `main`, `feature/one` (packed), `loose`, the tag `v1`.
fn cloned() -> Desk {
    let desk = Desk::new();
    let origin = desk.at("origin");
    desk.start(&origin);
    for branch in ["feature/one", "there", "deep/er/still"] {
        desk.git(&origin, &["branch", branch]);
    }
    desk.git(&origin, &["tag", "v1"]);
    fs::remove_dir(&desk.folder).unwrap();
    desk.git(desk.top.path(), &["clone", "-q", "origin", "work"]);
    desk.git(
        &desk.folder,
        &["branch", "-q", "feature/one", "origin/feature/one"],
    );
    desk.git(&desk.folder, &["pack-refs", "--all"]);
    desk.git(&desk.folder, &["branch", "-q", "loose"]);
    desk.git(&desk.folder, &["remote", "add", "fork", "nowhere"]);
    desk
}

#[test]
fn each_command_gets_the_names_it_takes() {
    let desk = cloned();
    let here = ["feature/one", "loose", "main"];
    let long = [
        "origin/deep/er/still",
        "origin/feature/one",
        "origin/main",
        "origin/there",
    ];
    let only_there = ["deep/er/still", "there"];
    let all = [&here[..], &long, &["v1"]].concat();
    for (line, names) in [
        ("git checkout ", [&here[..], &only_there, &long, &["v1"]].concat()),
        ("git checkout -b new ", all.clone()),
        ("git checkout main ", vec![]),
        ("git checkout -b ", vec![]),
        ("git checkout -- ", vec![]),
        ("git switch ", [&here[..], &only_there].concat()),
        ("git switch --detach ", all.clone()),
        ("git switch -c new ", all.clone()),
        ("git merge ", all.clone()),
        ("git log ", all.clone()),
        ("git log --oneline -n 3 ", all.clone()),
        ("git log -n ", vec![]),
        ("git rebase --onto ", all.clone()),
        ("git restore --source ", all.clone()),
        ("git branch ", vec![]),
        ("git branch new ", all.clone()),
        ("git branch -d ", here.to_vec()),
        ("git branch -d loose ", here.to_vec()),
        ("git branch -dr ", long.to_vec()),
        ("git branch -u ", long.to_vec()),
        ("git tag ", vec![]),
        ("git tag new ", all.clone()),
        ("git tag -d ", vec!["v1"]),
        ("git push ", vec!["fork", "origin"]),
        ("git push origin ", [&here[..], &["v1"]].concat()),
        ("git push -o x origin ", [&here[..], &["v1"]].concat()),
        (
            "git push --delete origin ",
            vec!["deep/er/still", "feature/one", "main", "there"],
        ),
        (
            "git fetch origin ",
            vec!["deep/er/still", "feature/one", "main", "there"],
        ),
        ("git fetch fork ", vec![]),
        ("git pull ", vec!["fork", "origin"]),
        ("git remote remove ", vec!["fork", "origin"]),
        ("git remote add ", vec![]),
        ("git bisect good ", all.clone()),
        ("git worktree add ../x ", all.clone()),
        ("git -c a.b=c --no-pager merge ", all.clone()),
        ("/usr/bin/git merge ", all.clone()),
        ("sudo git merge ", all.clone()),
        ("git status ", vec![]),
        ("hg merge ", vec![]),
    ] {
        assert_eq!(desk.texts(line), names, "{line:?}");
    }
}

#[test]
fn the_typed_part_picks_the_names_and_their_order() {
    let desk = Desk::repository();
    for branch in ["xone", "one", "o/n/e", "ONE-more", "two"] {
        desk.git(&desk.folder, &["branch", branch]);
    }
    assert_eq!(desk.texts("git merge one"), ["ONE-more", "one", "xone", "o/n/e"]);
    assert_eq!(desk.texts("git merge 'tw"), ["two"]);
    assert_eq!(desk.texts("git merge \"tw"), ["two"]);
    assert!(desk.texts("git merge zzz").is_empty());
}

#[test]
fn a_range_and_a_refspec_are_completed_behind_their_sign() {
    let desk = cloned();
    for (line, at) in [
        ("git log main..lo", 14),
        ("git log main...lo", 15),
        ("git log ^lo", 9),
        ("git push origin main:lo", 21),
        ("git push origin +lo", 17),
        ("git restore --source=lo", 21),
    ] {
        let list = desk.look(line);
        let found: Vec<_> = list
            .rows
            .iter()
            .map(|row| (&*row.text, row.replaces.clone()))
            .collect();
        assert_eq!(found, [("loose", at..line.len())], "{line:?}");
    }
}

#[test]
fn a_row_says_what_it_is_and_where_else() {
    let desk = cloned();
    let rows = desk.look("git checkout ").rows;
    let row = |name: &str| rows.iter().find(|row| &*row.label == name).unwrap();
    let read = ("read", "from the folder’s files: git was not started");
    // without a sentence the view has one for each kind
    for (name, kind, about, known) in [
        (
            "main",
            Kind::Branch,
            "The branch you are on.",
            vec![("also on", "origin"), read],
        ),
        ("feature/one", Kind::Branch, "", vec![("also on", "origin"), read]),
        ("loose", Kind::Branch, "", vec![read]),
        ("there", Kind::Branch, "", vec![("on", "origin"), read]),
        ("origin/main", Kind::Branch, "", vec![read]),
        ("v1", Kind::Tag, "", vec![read]),
    ] {
        let row = row(name);
        assert_eq!((row.kind, &*row.about), (kind, about), "{name}");
        assert_eq!(facts(row), known, "{name}");
        assert!(row.space);
    }
    let remotes = desk.look("git push ").rows;
    assert_eq!(remotes.len(), 2);
    for row in &remotes {
        assert_eq!((row.kind, facts(row)), (Kind::Remote, vec![read]));
    }
    // what is asked for is the one there, whether or not it is here too
    for row in desk.look("git push --delete origin ").rows {
        assert_eq!(facts(&row), [("on", "origin"), read], "{row:?}");
    }
}

#[test]
fn of_many_remotes_a_row_names_a_few() {
    let desk = cloned();
    let id = "1111111111111111111111111111111111111111";
    let mut packed = format!("{id} refs/remotes/b\u{202e}ad/loose\n{id} refs/remotes/b ad/loose\n");
    for (most, says) in [(2, "r0, r1"), (3, "r0, r1, r2"), (9, "r0, r1, r2 and 6 more")] {
        for n in 0..most {
            packed += &format!("{id} refs/remotes/r{n}/loose\n");
        }
        fs::write(desk.folder.join(".git/packed-refs"), &packed).unwrap();
        let list = desk.look("git switch loo");
        assert_eq!(list.rows.len(), 1);
        assert_eq!(facts(&list.rows[0])[0], ("also on", says));
    }
}

#[test]
fn a_linked_work_tree_a_submodule_and_a_bare_repository_have_their_names_too() {
    let mut desk = cloned();
    desk.git(&desk.folder, &["worktree", "add", "-q", "../linked", "loose"]);
    desk.git(&desk.folder, &["submodule", "--quiet", "add", "../origin", "sub"]);
    desk.git(desk.top.path(), &["clone", "-q", "--bare", "origin", "bare"]);
    fs::create_dir(desk.at("work/below")).unwrap();
    let repository = desk.folder.clone();
    for (folder, line, name) in [
        (desk.at("linked"), "git branch -d ", "feature/one"),
        (repository.join("sub"), "git switch ", "deep/er/still"),
        (desk.at("bare"), "git branch -d ", "there"),
        (repository.join("below"), "git branch -d ", "loose"),
        (desk.at("bin"), "git -C ../work -C below branch -d ", "loose"),
        (desk.at("bin"), "git --git-dir ../work/.git branch -d ", "loose"),
        (desk.at("home"), "git -C '~/../work' branch -d ", "loose"),
    ] {
        desk.folder = folder;
        let found = desk.texts(line);
        assert!(
            found.iter().any(|n| n == name),
            "{line:?} in {:?}: {found:?}",
            desk.folder
        );
    }
    assert_eq!(
        desk.look("git -C $somewhere branch -d ").rows,
        [],
        "nobody knows yet which folder that is"
    );
}

#[test]
fn a_repository_that_keeps_its_names_another_way_says_that_git_knows() {
    let desk = Desk::new();
    desk.git(&desk.folder, &["init", "-q", "--ref-format=reftable"]);
    let list = desk.look("git checkout ");
    assert_eq!((list.rows.len(), list.only.as_deref()), (0, Some("git")));
    // and one without any has nothing to ask for
    let empty = Desk::new();
    assert_eq!(empty.look("git checkout ").only, None);
}

/// A name is somebody else's text: in the line it is one word and nothing more.
#[test]
fn a_name_reaches_the_program_as_it_is_and_runs_nothing() {
    let desk = Desk::repository();
    let names = [
        "a#b",
        "(echo_hi)",
        "$(hi)",
        "$env.HOME",
        "it's",
        "\"q\"",
        "a'b\"c$d(e)",
        "x;y",
        "a&b",
        "a|b",
        "{a}",
        "`hi`",
        "é",
        "a=b",
        "1..5",
        "!x",
        "<a",
        "a>b",
        "]",
        "#",
        "'",
        "\"",
    ];
    let mut planted = vec![];
    for name in names {
        let Some(row) = quote(name) else {
            panic!("{name} can't be written")
        };
        planted.push(format!("^printf '%s\\n' {row}"));
    }
    let out = Command::new(tool("nu"))
        .args(["-n", "-c", &planted.join("\n")])
        .env("HOME", desk.at("home"))
        .output()
        .unwrap();
    // only the last one's output is the script's, unless it goes to the terminal
    let out = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.lines().collect::<Vec<_>>(), names, "{planted:#?}");
}

#[test]
fn a_name_that_would_be_an_option_or_hides_something_is_left_out() {
    let desk = Desk::repository();
    let heads = desk.folder.join(".git/refs/heads");
    let id = fs::read(heads.join("main")).unwrap();
    for name in [
        "-d",
        "--upload-pack=x",
        "+main",
        "a\u{202e}b",
        "a\u{200b}b",
        "a b",
        "a\nb",
        "a\x1bb",
        "x.lock",
        ".hidden",
        "a..b",
        "a~1",
        "a^",
        "a:b",
        "a?",
        "a*",
        "a[b",
        "a\\b",
        "a@{b",
        "dot.",
        "HEAD",
        &"n".repeat(201),
    ] {
        fs::write(heads.join(name), &id).unwrap();
    }
    fs::write(heads.join("good"), &id).unwrap();
    fs::write(heads.join(std::ffi::OsStr::from_bytes(b"\xff")), &id).unwrap();
    let packed = "1111111111111111111111111111111111111111 refs/heads/";
    fs::write(
        desk.folder.join(".git/packed-refs"),
        format!("# pack-refs with: peeled\n{packed}--exec=x\n^{packed}\n{packed}a/../../b\n{packed}also\nnonsense\n{packed}"),
    )
    .unwrap();
    assert_eq!(desk.texts("git merge "), ["also", "good", "main"]);
    let config = desk.folder.join(".git/config");
    let mut text = fs::read_to_string(&config).unwrap();
    text += "[remote \"--upload-pack=touch x\"]\n[remote \"-x\"]\n[remote \"a b\"]\n[remote \"fine\"] url = x\n  [ remote \"odd\" ]\n";
    fs::write(&config, text).unwrap();
    assert_eq!(desk.texts("git push "), ["fine"]);
}

/// The same names behind that of a remote, where a plain clone brings them. Once `origin/` is off they
/// would be options.
#[test]
fn a_remotes_branch_that_would_be_an_option_is_left_out() {
    let desk = cloned();
    let id = "1111111111111111111111111111111111111111";
    let away = desk.folder.join(".git/refs/remotes/origin");
    fs::create_dir_all(away.join("deep")).unwrap();
    for name in ["-f", "--upload-pack=x", "+main", "@", "deep/-x"] {
        fs::write(away.join(name), id).unwrap();
    }
    let packed = desk.folder.join(".git/packed-refs");
    let text = fs::read_to_string(&packed).unwrap();
    fs::write(
        &packed,
        format!("{text}{id} refs/remotes/origin/--exec=y\n{id} refs/tags/-t\n{id} refs/remotes/fork/-g\n"),
    )
    .unwrap();
    for line in [
        "git checkout ",
        "git switch ",
        "git merge ",
        "git log main..",
        "git fetch origin ",
        "git pull origin ",
        "git fetch origin main:",
        "git push -d origin ",
        "git push origin --delete ",
        "git push origin main:",
        "git branch -dr ",
        "git branch -u ",
        "git tag -d ",
        "git fetch fork ",
    ] {
        for text in desk.texts(line) {
            let start = text.trim_start_matches(['\'', '"']);
            assert!(!start.starts_with(['-', '+', '@']), "{line:?} offers {text:?}");
            assert!(
                !text.contains("/-") || text == "deep/-x" || text == "origin/deep/-x",
                "{line:?} offers {text:?}"
            );
        }
    }
    assert!(desk.texts("git fetch origin ").contains(&"there".into()));
}

#[test]
fn no_more_rows_than_fit_and_the_list_says_so() {
    let desk = Desk::repository();
    let id = "1111111111111111111111111111111111111111";
    let mut packed: String = (0..5000).map(|n| format!("{id} refs/heads/b{n:04}\n")).collect();
    packed += &format!("{id} refs/heads/zz-last\n");
    fs::write(desk.folder.join(".git/packed-refs"), packed).unwrap();
    let list = desk.look("git merge ");
    assert_eq!((list.rows.len(), list.more), (crate::suggest::MOST_ROWS, true));
    let list = desk.look("git merge zz");
    assert_eq!((list.rows.len(), list.more), (1, false));
}
