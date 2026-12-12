// SPDX-FileCopyrightText: 2026 Daniel Paes
// SPDX-License-Identifier: Apache-2.0

use runi_tree::{ErrorKind, Metric, Tree, diff};

fn chain(n: usize) -> Tree<String> {
    let mut t = Tree::new();
    t.add_root("r".into()).unwrap();
    let mut prev = "r".to_string();
    for i in 0..n {
        let id = format!("n{i:04}");
        t.add(id.clone(), prev.clone()).unwrap();
        prev = id;
    }
    t
}

#[test]
fn add_rejects_a_duplicate_and_an_unknown_parent() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("a".into()).unwrap();
    assert_eq!(t.add_root("a".into()).unwrap_err().kind(), ErrorKind::Exists);
    assert_eq!(
        t.add("b".into(), "nope".into()).unwrap_err().kind(),
        ErrorKind::Unknown
    );
    assert_eq!(t.len(), 1);
}

#[test]
fn a_root_is_its_own_parent() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.add("c".into(), "r".into()).unwrap();
    assert_eq!(t.parent("r").unwrap(), "r");
    assert_eq!(t.parent("c").unwrap(), "r");
    assert_eq!(t.depth("r"), Some(0));
    assert_eq!(t.depth("c"), Some(1));
    assert_eq!(t.path("c"), vec!["r".to_string(), "c".to_string()]);
    assert_eq!(t.parent("gone"), None);
}

#[test]
fn sums_follow_the_structure() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("/".into()).unwrap();
    t.add("/a".into(), "/".into()).unwrap();
    t.add("/a/x".into(), "/a".into()).unwrap();
    t.add("/b".into(), "/".into()).unwrap();
    t.set("/a/x", 10.0).unwrap();
    t.set("/b", 5.0).unwrap();
    assert_eq!(t.sum("/"), 15.0);
    assert_eq!(t.sum("/a"), 10.0);
    assert_eq!(t.own("/a"), 0.0);
    assert_eq!(t.own("/a/x"), 10.0);
    // A node that is not there is NaN, not an error.
    assert!(t.sum("/nope").is_nan());
    assert!(t.own("/nope").is_nan());
}

#[test]
fn max_breaks_ties_on_the_smaller_key() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for k in ["b", "a", "c"] {
        t.add(k.into(), "r".into()).unwrap();
        t.set(k, 7.0).unwrap();
    }
    let (v, at) = t.max("r").unwrap();
    assert_eq!(v, 7.0);
    assert_eq!(at, "a", "a tie must go to the smaller key");
}

#[test]
fn max_tracks_a_decrease_not_just_an_increase() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for k in ["a", "b"] {
        t.add(k.into(), "r".into()).unwrap();
    }
    t.set("a", 10.0).unwrap();
    t.set("b", 3.0).unwrap();
    assert_eq!(t.max("r").unwrap(), (10.0, "a".into()));
    t.set("a", 1.0).unwrap(); // the leader drops
    assert_eq!(t.max("r").unwrap(), (3.0, "b".into()));
}

#[test]
fn move_carries_the_subtree_and_its_weight() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for (id, p) in [("a", "r"), ("b", "r"), ("x", "a"), ("y", "x")] {
        t.add(id.into(), p.into()).unwrap();
    }
    t.set("x", 4.0).unwrap();
    t.set("y", 6.0).unwrap();
    assert_eq!(t.sum("a"), 10.0);
    assert_eq!(t.sum("b"), 0.0);
    t.move_to("x", "b").unwrap();
    assert_eq!(t.sum("a"), 0.0);
    assert_eq!(t.sum("b"), 10.0);
    assert_eq!(t.sum("r"), 10.0, "the root total must not change");
    assert_eq!(t.parent("y").unwrap(), "x", "y rides along");
}

#[test]
fn move_refuses_a_cycle_and_changes_nothing() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for (id, p) in [("a", "r"), ("b", "a"), ("c", "b")] {
        t.add(id.into(), p.into()).unwrap();
    }
    assert_eq!(
        t.move_to("a", "c").unwrap_err().kind(),
        ErrorKind::Cycle
    );
    assert_eq!(t.move_to("a", "a"), Ok(()), "to itself = make a root");
    assert_eq!(t.parent("a").unwrap(), "a");
    assert_eq!(t.depth("c"), Some(2));
}

#[test]
fn move_to_the_same_parent_does_nothing() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.add("a".into(), "r".into()).unwrap();
    t.set("a", 3.0).unwrap();
    t.move_to("a", "r").unwrap();
    assert_eq!(t.sum("r"), 3.0, "the weight must not be double counted");
}

#[test]
fn remove_wants_a_leaf_but_remove_subtree_does_not() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for (id, p) in [("a", "r"), ("x", "a"), ("y", "a")] {
        t.add(id.into(), p.into()).unwrap();
    }
    t.set("x", 2.0).unwrap();
    t.set("y", 3.0).unwrap();
    assert_eq!(
        t.remove("a").unwrap_err().kind(),
        ErrorKind::HasChildren
    );
    assert_eq!(t.remove_subtree("a").unwrap(), 3);
    assert_eq!(t.sum("r"), 0.0);
    assert_eq!(t.len(), 1);
    assert_eq!(
        t.remove("ghost").unwrap_err().kind(),
        ErrorKind::Unknown
    );
}

#[test]
fn removing_a_leaf_takes_its_value_off_the_ancestors() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.add("a".into(), "r".into()).unwrap();
    t.set("a", 9.0).unwrap();
    t.remove("a").unwrap();
    assert_eq!(t.sum("r"), 0.0);
    assert!(t.max("r").is_some());
}

#[test]
fn a_removed_slot_is_reused_without_corrupting_anything() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for i in 0..8 {
        t.add(format!("n{i}"), "r".into()).unwrap();
        t.set(format!("n{i}").as_str(), i as f64).unwrap();
    }
    for i in 0..8 {
        t.remove(format!("n{i}").as_str()).unwrap();
    }
    assert_eq!(t.len(), 1);
    assert_eq!(t.sum("r"), 0.0);
    // The same slots come back; the new nodes must be clean.
    for i in 0..8 {
        t.add(format!("m{i}"), "r".into()).unwrap();
    }
    assert_eq!(t.sum("r"), 0.0, "a reused slot kept an old value");
    assert_eq!(t.children("r").len(), 8);
    t.set("m3", 4.0).unwrap();
    assert_eq!(t.max("r").unwrap(), (4.0, "m3".into()));
}

#[test]
fn children_come_back_in_key_order() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for k in ["d", "a", "c", "b"] {
        t.add(k.into(), "r".into()).unwrap();
    }
    assert_eq!(t.children("r"), vec!["a", "b", "c", "d"]);
    assert!(t.children("nope").is_empty());
}

#[test]
fn set_refuses_what_would_poison_every_sum_above_it() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.set("r", 1.0).unwrap();
    for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 1e300] {
        assert_eq!(
            t.set("r", bad).unwrap_err().kind(),
            ErrorKind::Value,
            "{bad} must be refused"
        );
    }
    assert_eq!(t.sum("r"), 1.0, "a refused set must change nothing");
    assert_eq!(
        t.set("ghost", 1.0).unwrap_err().kind(),
        ErrorKind::Unknown
    );
}

#[test]
fn minus_zero_is_stored_as_plus_zero() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.set("r", -0.0).unwrap();
    assert!(t.own("r").is_sign_positive());
}

#[test]
fn compensated_sums_beat_a_naive_running_total() {
    // A large value with many tiny ones added and removed around it: the
    // classic case where a naive running sum loses the small terms.
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.add("big".into(), "r".into()).unwrap();
    t.set("big", 1e16).unwrap();
    for i in 0..2000 {
        t.add(format!("s{i:05}"), "r".into()).unwrap();
        t.set(format!("s{i:05}").as_str(), 1.0).unwrap();
    }
    let got = t.sum("r");
    let want = 1e16 + 2000.0;
    assert_eq!(got, want, "compensated sum lost the small terms: {got} vs {want}");
}

#[test]
fn rebuild_agrees_with_the_incremental_sums() {
    let mut t = chain(200);
    for i in 0..200 {
        t.set(format!("n{i:04}").as_str(), (i as f64) * 0.1).unwrap();
    }
    let before = t.sum("r");
    t.rebuild();
    let after = t.sum("r");
    assert!(
        (before - after).abs() <= f64::EPSILON * after.abs() * 8.0,
        "rebuild disagreed: {before} vs {after}"
    );
}

#[test]
fn deep_chains_keep_every_ancestor_current() {
    let mut t = chain(500);
    t.set("n0499", 42.0).unwrap();
    assert_eq!(t.sum("r"), 42.0);
    assert_eq!(t.max("r").unwrap(), (42.0, "n0499".into()));
    assert_eq!(t.depth("n0499"), Some(500));
}

#[test]
fn top_k_ranks_descendants_only() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for (id, v) in [("a", 5.0), ("b", 9.0), ("c", 1.0)] {
        t.add(id.into(), "r".into()).unwrap();
        t.set(id, v).unwrap();
    }
    t.set("r", 100.0).unwrap(); // the root must not be a candidate
    let top = t.top_k("r", 2, Metric::ByOwn);
    assert_eq!(top.len(), 2);
    assert_eq!(top[0].id, "b");
    assert_eq!(top[0].value, 9.0);
    assert_eq!(top[1].id, "a");
    assert!(
        !top.iter().any(|e| e.id == "r"),
        "top_k must not include the node itself"
    );
}

#[test]
fn top_k_by_sum_differs_from_by_own() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.add("heavy_child".into(), "r".into()).unwrap();
    t.add("leaf".into(), "heavy_child".into()).unwrap();
    t.add("plain".into(), "r".into()).unwrap();
    t.set("leaf", 50.0).unwrap();
    t.set("plain", 10.0).unwrap();
    // by own: heavy_child owns nothing
    let own = t.top_k("r", 1, Metric::ByOwn);
    assert_eq!(own[0].id, "leaf");
    // by sum: heavy_child carries its leaf
    let sum = t.top_k("r", 1, Metric::BySum);
    assert_eq!(sum[0].id, "heavy_child");
    assert_eq!(sum[0].value, 50.0);
}

#[test]
fn top_k_is_deterministic_on_ties_and_clamps_k() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for k in ["d", "a", "c", "b"] {
        t.add(k.into(), "r".into()).unwrap();
        t.set(k, 1.0).unwrap();
    }
    let top = t.top_k("r", 3, Metric::ByOwn);
    assert_eq!(
        top.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        vec!["a", "b", "c"],
        "ties must go to the smaller key, in order"
    );
    // k larger than the subtree, and k = 0, and an unknown id
    assert_eq!(t.top_k("r", 99, Metric::ByOwn).len(), 4);
    assert!(t.top_k("r", 0, Metric::ByOwn).is_empty());
    assert!(t.top_k("ghost", 3, Metric::ByOwn).is_empty());
}

#[test]
fn top_k_into_appends_and_keeps_what_was_there() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.add("a".into(), "r".into()).unwrap();
    t.set("a", 1.0).unwrap();
    let mut dst = t.top_k("r", 1, Metric::ByOwn);
    t.top_k_into("r", 1, Metric::ByOwn, &mut dst);
    assert_eq!(dst.len(), 2, "the existing entry must survive");
}

#[test]
fn snapshot_and_diff_report_what_moved() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    for (id, p) in [("a", "r"), ("b", "r"), ("x", "a")] {
        t.add(id.into(), p.into()).unwrap();
    }
    let before = t.snapshot();
    t.move_to("x", "b").unwrap();
    t.add("new".into(), "r".into()).unwrap();
    t.remove("new").unwrap();
    t.add("fresh".into(), "r".into()).unwrap();
    t.remove_subtree("a").unwrap();
    let after = t.snapshot();

    let c = diff(&before, &after);
    assert_eq!(c.added, vec!["fresh".to_string()]);
    assert_eq!(c.removed, vec!["a".to_string()]);
    assert_eq!(c.moved.len(), 1);
    assert_eq!(c.moved[0].id, "x");
    assert_eq!(c.moved[0].from, "a");
    assert_eq!(c.moved[0].to, "b");
    assert!(!c.is_empty());

    // A snapshot compared with itself reports nothing.
    assert!(diff(&after, &after).is_empty());
}

#[test]
fn snapshot_records_a_root_as_its_own_parent() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r".into()).unwrap();
    t.add("c".into(), "r".into()).unwrap();
    let s = t.snapshot();
    assert_eq!(s.len(), 2);
    assert_eq!(s.parent("r").unwrap(), "r");
    assert_eq!(s.parent("c").unwrap(), "r");
    assert_eq!(s.parent("ghost"), None);
    let ids: Vec<&String> = s.iter().map(|(a, _)| a).collect();
    assert_eq!(ids, vec!["c", "r"], "a snapshot iterates in key order");
}

#[test]
fn a_forest_keeps_its_roots_apart() {
    let mut t: Tree<String> = Tree::new();
    t.add_root("r1".into()).unwrap();
    t.add_root("r2".into()).unwrap();
    t.add("a".into(), "r1".into()).unwrap();
    t.set("a", 5.0).unwrap();
    assert_eq!(t.sum("r1"), 5.0);
    assert_eq!(t.sum("r2"), 0.0);
    assert_eq!(t.roots(), vec!["r1".to_string(), "r2".to_string()]);
}

#[test]
fn an_empty_tree_answers_without_panicking() {
    let t: Tree<String> = Tree::new();
    assert!(t.is_empty());
    assert_eq!(t.len(), 0);
    assert!(t.sum("x").is_nan());
    assert!(t.snapshot().is_empty());
    assert!(t.roots().is_empty());
    assert!(!t.contains("x"));
}
