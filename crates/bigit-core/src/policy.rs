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
