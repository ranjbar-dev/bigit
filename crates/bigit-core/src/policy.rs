#[derive(Clone, Copy)]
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
}
pub enum Resource {
    Liveness,
    OpenApi,
}

pub fn can(_actor: Actor, action: Action, resource: Resource) -> bool {
    matches!(
        (action, resource),
        (Action::Read, Resource::Liveness | Resource::OpenApi)
    )
}
