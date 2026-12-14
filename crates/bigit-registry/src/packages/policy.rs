//! Who may read, publish and delete packages (docs/REGISTRY.md §2): one pure decision for
//! every package endpoint, so the matrix is tested in one place.
//!
//! * A credential without any package scope is refused before anything is looked up
//!   ([`Decision::Forbidden`] whatever the target, so nothing leaks).
//! * Projects the principal cannot see, and projects with packages switched off, are
//!   [`Decision::Hidden`] (clients answer "not found").
//! * Read: Reporter+, or any signed-in user on an internal project. Publish (and dist-tags,
//!   yank): Developer+. Delete, unpublish, deprecate: Maintainer+. No writes to archived
//!   projects.
//! * Deploy tokens act by their scopes on their own project only and never delete. Project
//!   tokens use their bot's role on their own project. `CI_JOB_TOKEN` reads and publishes
//!   (CI-9) in its own project with the job user's role capped at Developer, and never
//!   deletes.

/// The kind of credential and the package scopes it carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Credential {
    /// A personal access token: `read_package`/`write_package`, or `api`/`read_api`.
    Personal { read: bool, write: bool },
    /// A project access token (a bot member of the project).
    Project { read: bool, write: bool },
    /// A deploy token (no role, scopes only).
    Deploy { read: bool, write: bool },
    /// `CI_JOB_TOKEN`.
    Job { read: bool },
}

/// What is asked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    Read,
    Write,
    Delete,
}

/// The target project as the principal sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subject {
    pub packages_enabled: bool,
    pub archived: bool,
    pub internal: bool,
    /// The principal's effective level (0 without membership).
    pub level: i16,
    /// For project-bound credentials: the target is the credential's project.
    pub own_project: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow,
    /// Not found, for this principal.
    Hidden,
    /// Visible but not allowed (missing scope or role, archived project).
    Forbidden,
}

const REPORTER: i16 = 20;
const DEVELOPER: i16 = 30;
const MAINTAINER: i16 = 40;

/// Whether the credential's scopes allow `need` at all (checked before any lookup).
pub fn scoped(credential: Credential, need: Need) -> bool {
    match credential {
        Credential::Personal { read, write }
        | Credential::Project { read, write }
        | Credential::Deploy { read, write } => match need {
            Need::Read => read || write,
            Need::Write | Need::Delete => write,
        },
        Credential::Job { read } => match need {
            Need::Read => read,
            Need::Write => true,
            Need::Delete => false,
        },
    }
}

/// The decision for `credential` asking `need` on `subject`.
pub fn decide(credential: Credential, subject: Subject, need: Need) -> Decision {
    if !scoped(credential, need) {
        return Decision::Forbidden;
    }
    let bound = !matches!(credential, Credential::Personal { .. });
    if !subject.packages_enabled || (bound && !subject.own_project) {
        return Decision::Hidden;
    }
    if let Credential::Deploy { .. } = credential {
        return match need {
            Need::Read => Decision::Allow,
            Need::Write if !subject.archived => Decision::Allow,
            _ => Decision::Forbidden,
        };
    }
    let level = match credential {
        Credential::Job { .. } => subject.level.min(DEVELOPER),
        _ => subject.level,
    };
    if level < REPORTER && !subject.internal {
        return Decision::Hidden;
    }
    let minimum = match need {
        Need::Read => return Decision::Allow,
        Need::Write => DEVELOPER,
        Need::Delete => MAINTAINER,
    };
    if level >= minimum && !subject.archived {
        Decision::Allow
    } else {
        Decision::Forbidden
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Decision::*;

    fn subject(level: i16) -> Subject {
        Subject {
            packages_enabled: true,
            archived: false,
            internal: false,
            level,
            own_project: true,
        }
    }

    #[test]
    fn personal_matrix() {
        let full = Credential::Personal {
            read: true,
            write: true,
        };
        for (level, read, write, delete) in [
            (0, Hidden, Hidden, Hidden),
            (10, Hidden, Hidden, Hidden),
            (20, Allow, Forbidden, Forbidden),
            (30, Allow, Allow, Forbidden),
            (40, Allow, Allow, Allow),
            (50, Allow, Allow, Allow),
        ] {
            let s = subject(level);
            assert_eq!(decide(full, s, Need::Read), read, "{level}");
            assert_eq!(decide(full, s, Need::Write), write, "{level}");
            assert_eq!(decide(full, s, Need::Delete), delete, "{level}");
        }
        let internal = Subject {
            internal: true,
            ..subject(0)
        };
        assert_eq!(decide(full, internal, Need::Read), Allow);
        assert_eq!(decide(full, internal, Need::Write), Forbidden);
        let read_only = Credential::Personal {
            read: true,
            write: false,
        };
        assert_eq!(decide(read_only, subject(50), Need::Write), Forbidden);
        let none = Credential::Personal {
            read: false,
            write: false,
        };
        // Refused before the target matters: the same answer for hidden projects.
        assert_eq!(decide(none, subject(0), Need::Read), Forbidden);
        assert_eq!(decide(none, subject(50), Need::Read), Forbidden);
        let archived = Subject {
            archived: true,
            ..subject(50)
        };
        assert_eq!(decide(full, archived, Need::Read), Allow);
        assert_eq!(decide(full, archived, Need::Write), Forbidden);
        let off = Subject {
            packages_enabled: false,
            ..subject(50)
        };
        assert_eq!(decide(full, off, Need::Read), Hidden);
    }

    #[test]
    fn bound_credentials() {
        let other = Subject {
            own_project: false,
            ..subject(50)
        };
        let job = Credential::Job { read: true };
        assert_eq!(decide(job, subject(30), Need::Read), Allow);
        assert_eq!(decide(job, subject(30), Need::Write), Allow);
        assert_eq!(decide(job, subject(50), Need::Delete), Forbidden);
        assert_eq!(decide(job, subject(20), Need::Write), Forbidden);
        assert_eq!(decide(job, other, Need::Read), Hidden);
        let deploy = Credential::Deploy {
            read: true,
            write: false,
        };
        assert_eq!(decide(deploy, subject(0), Need::Read), Allow);
        assert_eq!(decide(deploy, subject(0), Need::Write), Forbidden);
        assert_eq!(decide(deploy, other, Need::Read), Hidden);
        let deploy_w = Credential::Deploy {
            read: false,
            write: true,
        };
        assert_eq!(decide(deploy_w, subject(0), Need::Write), Allow);
        assert_eq!(decide(deploy_w, subject(0), Need::Delete), Forbidden);
        let bot = Credential::Project {
            read: true,
            write: true,
        };
        assert_eq!(decide(bot, subject(40), Need::Delete), Allow);
        assert_eq!(decide(bot, subject(30), Need::Delete), Forbidden);
        assert_eq!(decide(bot, other, Need::Read), Hidden);
    }
}
