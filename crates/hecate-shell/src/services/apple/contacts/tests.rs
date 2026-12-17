use super::*;

fn people() -> Vec<Contact> {
    read(
        r#"[
        {"uid": "1", "name": "Kovács Anna", "first": "Anna", "last": "Kovács",
         "phones": [{"type": "cell", "value": "+36 30 123 4567"}], "account": "iCloud"},
        {"uid": "2", "name": "Kuro", "nickname": "kuro", "emails": [{"type": "home", "value": "kuro@example.org"}]},
        {"uid": "3", "name": "Bea Nagy", "org": "Haiiro Ltd"}
    ]"#,
    )
}

#[test]
fn fold_drops_accents_case_and_spaces() {
    assert_eq!(fold("  Kovács   Ánna "), "kovacs anna");
    assert_eq!(fold("Őrs Ünő"), "ors uno");
}

#[test]
fn search_ranks_as_the_qml_did() {
    let list = people();
    let names = |q: &str| {
        search(&list, q, 3)
            .iter()
            .map(|c| c.uid.clone())
            .collect::<Vec<_>>()
    };
    // the whole name, either order, accents off
    assert_eq!(names("kovacs anna"), ["1"]);
    assert_eq!(names("anna kovacs"), ["1"]);
    assert_eq!(names("kuro"), ["2"]);
    assert_eq!(names("haiiro"), ["3"]);
    assert_eq!(names("kuro@ex"), ["2"]);
    assert_eq!(names("06 30 123 4567"), ["1"]);
    assert!(names("").is_empty());
    assert!(names("zzz").is_empty());
}

#[test]
fn scores_follow_contacts_qml() {
    let list = people();
    let q = fold("anna");
    let words: Vec<&str> = q.split(' ').collect();
    assert_eq!(score(&list[0], &q, &words), 90);
    let q = fold("kovács");
    assert_eq!(score(&list[0], &q, &[q.as_str()]), 85);
}
