#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Actor {
    Anonymous,
    NonMember,
    Guest,
    Reporter,
    Developer,
    Maintainer,
    Owner,
    Admin,
}
pub enum Action {
    Read,
    Create,
    ManageMembers,
    ManageProject,
}
pub enum Resource {
    SshHostKey,
    Liveness,
    OpenApi,
    Account,
    Namespace,
    InternalProject,
}

impl Actor {
    pub fn from_level(level: i16) -> Self {
        match level {
            10 => Self::Guest,
            20 => Self::Reporter,
            30 => Self::Developer,
            40 => Self::Maintainer,
            50 => Self::Owner,
            _ => Self::NonMember,
        }
    }
}

pub fn can(actor: Actor, action: Action, resource: Resource) -> bool {
    match (action, resource) {
        (Action::Read, Resource::SshHostKey | Resource::Liveness | Resource::OpenApi) => true,
        (Action::Read | Action::Create, Resource::Account)
        | (Action::Read, Resource::InternalProject) => actor != Actor::Anonymous,
        (Action::Read, Resource::Namespace) => actor >= Actor::Guest,
        (Action::Create, Resource::Namespace) => actor >= Actor::Maintainer,
        (Action::ManageMembers | Action::ManageProject, Resource::Namespace) => {
            actor >= Actor::Owner
        }
        _ => false,
    }
}

/// How a signed-in viewer sees a group (docs/SECURITY.md "Limited group visibility").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupView {
    /// No role and nothing inside the group: the group is hidden (404).
    Hidden,
    /// No role, but a direct member of a project or group inside it (GitLab CE
    /// `has_projects`): the overview, the filtered children, members and the group's
    /// planning reads. Never an access level: every role check still sees level 0.
    Limited,
    /// A Guest or higher role on the group (direct or inherited).
    Member(Actor),
}
impl GroupView {
    pub fn of(level: i16, limited: bool) -> Self {
        match Actor::from_level(level) {
            Actor::NonMember if limited => Self::Limited,
            Actor::NonMember => Self::Hidden,
            actor => Self::Member(actor),
        }
    }
    /// Reads open to limited viewers: anything the viewer may see at all.
    pub fn can_read(self) -> bool {
        self != Self::Hidden
    }
}

#[derive(Clone, Copy)]
pub enum IdentityAccess {
    Public,
    Pending,
    Authenticated,
    Sudo,
    AdminSudo,
}

pub fn can_identity(
    signed_in: bool,
    mfa_verified: bool,
    is_admin: bool,
    sudo: bool,
    access: IdentityAccess,
) -> bool {
    let verified = signed_in && mfa_verified;
    match access {
        IdentityAccess::Public => true,
        IdentityAccess::Pending => signed_in && !mfa_verified,
        IdentityAccess::Authenticated => verified,
        IdentityAccess::Sudo => verified && sudo,
        IdentityAccess::AdminSudo => verified && sudo && is_admin,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn role_matrix() {
        use Actor::*;
        for (i, actor) in [
            Anonymous, NonMember, Guest, Reporter, Developer, Maintainer, Owner, Admin,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(can(actor, Action::Read, Resource::Namespace), i >= 2);
            assert_eq!(can(actor, Action::Read, Resource::InternalProject), i >= 1);
            assert_eq!(can(actor, Action::Create, Resource::Namespace), i >= 5);
            assert_eq!(
                can(actor, Action::ManageProject, Resource::Namespace),
                i >= 6
            );
            assert_eq!(
                can(actor, Action::ManageMembers, Resource::Namespace),
                i >= 6
            );
        }
        assert_eq!(Actor::from_level(51), NonMember);
    }
    #[test]
    fn group_view() {
        assert_eq!(GroupView::of(0, false), GroupView::Hidden);
        assert_eq!(GroupView::of(0, true), GroupView::Limited);
        // A role always wins; an unknown level is no role.
        assert_eq!(GroupView::of(10, true), GroupView::Member(Actor::Guest));
        assert_eq!(GroupView::of(50, false), GroupView::Member(Actor::Owner));
        assert_eq!(GroupView::of(51, false), GroupView::Hidden);
        assert!(!GroupView::Hidden.can_read());
        assert!(GroupView::Limited.can_read());
        assert!(GroupView::of(10, false).can_read());
    }
    #[test]
    fn strict_elevation() {
        for flags in 0..16 {
            let allowed = |access| {
                can_identity(
                    flags & 1 != 0,
                    flags & 2 != 0,
                    flags & 4 != 0,
                    flags & 8 != 0,
                    access,
                )
            };
            assert_eq!(allowed(IdentityAccess::AdminSudo), flags == 15);
            assert_eq!(allowed(IdentityAccess::Sudo), flags & 11 == 11);
            assert_eq!(allowed(IdentityAccess::Authenticated), flags & 3 == 3);
            assert_eq!(allowed(IdentityAccess::Pending), flags & 3 == 1);
        }
    }
}
