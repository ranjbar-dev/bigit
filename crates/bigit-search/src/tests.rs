use super::*;

fn access(project: u64, internal: bool, namespaces: &[u64]) -> Option<Access> {
    Some(Access {
        project_id: project,
        internal,
        namespaces: namespaces.to_vec(),
    })
}

fn issue(id: u64, project: u64, ns: &[u64], title: &str, confidential: bool) -> EntityDoc {
    EntityDoc {
        kind: Kind::Issue,
        id,
        access: access(project, false, ns),
        title: title.into(),
        body: String::new(),
        confidential,
        author: 100,
        assignees: vec![101],
        open: true,
    }
}

fn page() -> Page {
    Page {
        offset: 0,
        limit: 20,
    }
}

fn q(text: &str) -> Query {
    query::parse(text, true).unwrap()
}

#[test]
fn lifecycle_and_version_rebuild() {
    let dir = tempfile::tempdir().unwrap();
    {
        let (e, fresh) = Engine::open(dir.path()).unwrap();
        assert!(fresh);
        e.put_entity(&issue(1, 7, &[3], "Crash in parseConfig", false))
            .unwrap();
        e.put_entity(&issue(2, 7, &[3], "Other", false)).unwrap();
        // Not visible before the commit.
        let v = Viewer {
            user_id: 1,
            guest_projects: vec![7],
            ..Viewer::default()
        };
        let hits = e
            .search_entities(Kind::Issue, &q("config"), &v, Scope::default(), &page())
            .unwrap();
        assert!(hits.items.is_empty());
        e.commit().unwrap();
        let hits = e
            .search_entities(Kind::Issue, &q("config"), &v, Scope::default(), &page())
            .unwrap();
        assert_eq!(hits.items, vec![1]);
        // Replace, then delete.
        e.put_entity(&issue(1, 7, &[3], "Renamed", false)).unwrap();
        e.commit().unwrap();
        assert!(
            e.search_entities(Kind::Issue, &q("config"), &v, Scope::default(), &page())
                .unwrap()
                .items
                .is_empty()
        );
        assert_eq!(
            e.search_entities(Kind::Issue, &q("renamed"), &v, Scope::default(), &page())
                .unwrap()
                .items,
            vec![1]
        );
        e.delete_entity(Kind::Issue, 1).unwrap();
        e.commit().unwrap();
        assert!(
            e.search_entities(Kind::Issue, &q("renamed"), &v, Scope::default(), &page())
                .unwrap()
                .items
                .is_empty()
        );
        assert_eq!(e.stats().entity_docs, 1);
    }
    // Reopening keeps the data.
    {
        let (e, fresh) = Engine::open(dir.path()).unwrap();
        assert!(!fresh);
        assert_eq!(e.stats().entity_docs, 1);
        assert!(e.stats().bytes > 0);
    }
    // A different schema version wipes the indexes.
    std::fs::write(dir.path().join("VERSION"), "0").unwrap();
    let (e, fresh) = Engine::open(dir.path()).unwrap();
    assert!(fresh);
    assert_eq!(e.stats().entity_docs, 0);
    // Uncommitted work can be dropped.
    e.put_entity(&issue(5, 7, &[3], "x", false)).unwrap();
    e.rollback().unwrap();
    e.commit().unwrap();
    assert_eq!(e.stats().entity_docs, 0);
}

#[test]
fn only_one_writer_per_directory() {
    let dir = tempfile::tempdir().unwrap();
    let (_e, _) = Engine::open(dir.path()).unwrap();
    assert!(Engine::open(dir.path()).is_err());
}

#[test]
fn access_filters() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = Engine::open(dir.path()).unwrap();
    // Project 7 private in namespace 3 (child of group namespace 2); project 8 internal.
    e.put_entity(&issue(1, 7, &[3, 2], "needle open", false))
        .unwrap();
    e.put_entity(&issue(2, 7, &[3, 2], "needle secret", true))
        .unwrap();
    let mut internal = issue(3, 8, &[9], "needle internal", false);
    internal.access = access(8, true, &[9]);
    e.put_entity(&internal).unwrap();
    let mut mr = issue(4, 7, &[3, 2], "needle mr", false);
    mr.kind = Kind::MergeRequest;
    e.put_entity(&mr).unwrap();
    e.put_entity(&EntityDoc {
        kind: Kind::Project,
        id: 7,
        access: access(7, false, &[3, 2]),
        title: "needle project".into(),
        body: String::new(),
        confidential: false,
        author: 0,
        assignees: vec![],
        open: true,
    })
    .unwrap();
    e.put_entity(&EntityDoc {
        kind: Kind::User,
        id: 55,
        access: None,
        title: "needle_user".into(),
        body: String::new(),
        confidential: false,
        author: 0,
        assignees: vec![],
        open: true,
    })
    .unwrap();
    e.commit().unwrap();
    let find = |kind, v: &Viewer| {
        let mut ids = e
            .search_entities(kind, &q("needle"), v, Scope::default(), &page())
            .unwrap()
            .items;
        ids.sort_unstable();
        ids
    };
    let stranger = Viewer {
        user_id: 1,
        ..Viewer::default()
    };
    assert_eq!(find(Kind::Issue, &stranger), vec![3]);
    assert!(find(Kind::MergeRequest, &stranger).is_empty());
    assert!(find(Kind::Project, &stranger).is_empty());
    assert_eq!(find(Kind::User, &stranger), vec![55]);
    // A group guest sees the project and the open issue, not the confidential one or MRs.
    let guest = Viewer {
        user_id: 1,
        guest_namespaces: vec![2],
        ..Viewer::default()
    };
    assert_eq!(find(Kind::Issue, &guest), vec![1, 3]);
    assert!(find(Kind::MergeRequest, &guest).is_empty());
    assert_eq!(find(Kind::Project, &guest), vec![7]);
    // A project reporter sees everything.
    let reporter = Viewer {
        user_id: 1,
        guest_projects: vec![7],
        reporter_projects: vec![7],
        ..Viewer::default()
    };
    assert_eq!(find(Kind::Issue, &reporter), vec![1, 2, 3]);
    assert_eq!(find(Kind::MergeRequest, &reporter), vec![4]);
    let restricted = Viewer {
        allowed_projects: Some(vec![8]),
        ..reporter.clone()
    };
    assert_eq!(find(Kind::Issue, &restricted), vec![3]);
    assert!(find(Kind::Project, &restricted).is_empty());
    assert!(find(Kind::MergeRequest, &restricted).is_empty());
    let none = Viewer {
        allowed_projects: Some(vec![]),
        ..restricted
    };
    assert!(find(Kind::Issue, &none).is_empty());
    // The assignee of the confidential issue sees it as a guest.
    let assignee = Viewer {
        user_id: 101,
        guest_projects: vec![7],
        ..Viewer::default()
    };
    assert_eq!(find(Kind::Issue, &assignee), vec![1, 2, 3]);
    // Scopes.
    let by_project = e
        .search_entities(
            Kind::Issue,
            &q("needle"),
            &reporter,
            Scope {
                project_id: Some(8),
                namespace_id: None,
            },
            &page(),
        )
        .unwrap();
    assert_eq!(by_project.items, vec![3]);
    let by_group = e
        .search_entities(
            Kind::Issue,
            &q("needle"),
            &reporter,
            Scope {
                project_id: None,
                namespace_id: Some(2),
            },
            &page(),
        )
        .unwrap();
    assert_eq!(by_group.items.len(), 2);
    // Removing a project's entities.
    e.delete_project_entities(7).unwrap();
    e.commit().unwrap();
    assert_eq!(find(Kind::Issue, &reporter), vec![3]);
    assert!(find(Kind::Project, &reporter).is_empty());
}

#[test]
fn code_search_filters_and_highlights() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = Engine::open(dir.path()).unwrap();
    let a = Access {
        project_id: 7,
        internal: false,
        namespaces: vec![3],
    };
    let put = |path: &str, content: &str| {
        e.put_code(&CodeDoc {
            access: a.clone(),
            path: path.into(),
            blob: "b".repeat(40),
            content: content.into(),
        })
        .unwrap();
    };
    put(
        "src/net/client.rs",
        "fn main() {}\nfn parseConfig(x: u8) {\n    x\n}\n",
    );
    put("src/lib.rs", "pub mod net;\n// parse config\n");
    put("web/app.ts", "export const parseConfig = () => 1;\n");
    put("README.md", "# Config parser\n");
    e.commit().unwrap();
    assert_eq!(e.code_files(7).unwrap(), 4);
    let v = Viewer {
        user_id: 1,
        reporter_projects: vec![7],
        ..Viewer::default()
    };
    let paths = |text: &str| {
        let mut p: Vec<String> = e
            .search_code(&q(text), &v, Scope::default(), &page())
            .unwrap()
            .items
            .into_iter()
            .map(|h| h.path)
            .collect();
        p.sort();
        p
    };
    assert_eq!(
        paths("parseconfig"),
        vec!["src/net/client.rs", "web/app.ts"]
    );
    assert_eq!(
        paths("config"),
        vec!["README.md", "src/lib.rs", "src/net/client.rs", "web/app.ts"]
    );
    assert_eq!(
        paths("\"parse config\""),
        vec!["src/lib.rs", "src/net/client.rs", "web/app.ts"]
    );
    assert_eq!(
        paths("config lang:rust"),
        vec!["src/lib.rs", "src/net/client.rs"]
    );
    assert_eq!(paths("config -lang:rust"), vec!["README.md", "web/app.ts"]);
    assert_eq!(paths("config path:src/net"), vec!["src/net/client.rs"]);
    assert_eq!(paths("config path:src/lib.rs"), vec!["src/lib.rs"]);
    assert_eq!(
        paths("config extension:ts extension:md"),
        vec!["README.md", "web/app.ts"]
    );
    assert_eq!(paths("config filename:readme.md"), vec!["README.md"]);
    // The path is searchable too.
    assert_eq!(paths("client"), vec!["src/net/client.rs"]);
    let hit = e
        .search_code(&q("parseconfig"), &v, Scope::default(), &page())
        .unwrap();
    let rs = hit.items.iter().find(|h| h.path.ends_with(".rs")).unwrap();
    assert_eq!(rs.lines[1].number, 2);
    assert_eq!(rs.lines[1].highlights, vec![[3, 14]]);
    // Access: a stranger sees nothing, an internal project is open to everyone.
    let stranger = Viewer {
        user_id: 2,
        guest_projects: vec![7],
        ..Viewer::default()
    };
    assert!(
        e.search_code(&q("config"), &stranger, Scope::default(), &page())
            .unwrap()
            .items
            .is_empty()
    );
    e.put_code(&CodeDoc {
        access: Access {
            project_id: 8,
            internal: true,
            namespaces: vec![4],
        },
        path: "x.rs".into(),
        blob: "c".repeat(40),
        content: "config".into(),
    })
    .unwrap();
    e.delete_code(7, "README.md").unwrap();
    e.commit().unwrap();
    let hits = e
        .search_code(&q("config"), &stranger, Scope::default(), &page())
        .unwrap();
    assert_eq!(hits.items.len(), 1);
    assert_eq!(hits.items[0].project_id, 8);
    // Three files of project 7 and the internal one.
    assert_eq!(paths("config").len(), 4);
    let restricted = Viewer {
        allowed_projects: Some(vec![7]),
        ..v.clone()
    };
    let hits = e
        .search_code(&q("config"), &restricted, Scope::default(), &page())
        .unwrap();
    assert_eq!(hits.items.len(), 3);
    assert!(hits.items.iter().all(|hit| hit.project_id == 7));
    e.delete_project_code(7).unwrap();
    e.commit().unwrap();
    assert_eq!(e.code_files(7).unwrap(), 0);
    assert_eq!(e.code_files(8).unwrap(), 1);
}

#[test]
fn pages_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let (e, _) = Engine::open(dir.path()).unwrap();
    for id in 1..=30 {
        e.put_entity(&issue(id, 7, &[3], "same words", false))
            .unwrap();
    }
    e.commit().unwrap();
    let v = Viewer {
        user_id: 1,
        guest_projects: vec![7],
        ..Viewer::default()
    };
    let first = e
        .search_entities(
            Kind::Issue,
            &q("words"),
            &v,
            Scope::default(),
            &Page {
                offset: 0,
                limit: 20,
            },
        )
        .unwrap();
    assert_eq!(first.items.len(), 20);
    assert!(first.more);
    let second = e
        .search_entities(
            Kind::Issue,
            &q("words"),
            &v,
            Scope::default(),
            &Page {
                offset: 20,
                limit: 20,
            },
        )
        .unwrap();
    assert_eq!(second.items.len(), 10);
    assert!(!second.more);
    let mut all = first.items;
    all.extend(second.items);
    all.sort_unstable();
    all.dedup();
    assert_eq!(all.len(), 30);
    let deep = e
        .search_entities(
            Kind::Issue,
            &q("words"),
            &v,
            Scope::default(),
            &Page {
                offset: 990,
                limit: 20,
            },
        )
        .unwrap();
    assert!(deep.items.is_empty() && !deep.more);
}
