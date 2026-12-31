//! Hook events as a published SDK declared them, where the API's own has more: the generated call
//! table hashes them for the mods of that SDK (`GROWN` in the generator's wire/older_events.rs).

/// [`crate::LivingHealEvent`] up to the SDK of c666da0ce8, before it lent a view of the entity.
/// Its bytes are the ones today's event crosses in, as the view is no part of them.
#[derive(horizon_mod_api_macros::Wire)]
pub(crate) struct LivingHealEvent {
    pub(crate) entity: u32,
    pub(crate) amount: f32,
    pub(crate) cancelled: bool,
}

/// Before the level and position were supplied the attachment notice
/// carried only the type and the attached block entity.
#[derive(horizon_mod_api_macros::Wire)]
pub(crate) struct BlockEntityOnLoadEvent {
    pub(crate) id: crate::BlockEntityTypeKey,
    pub(crate) entity: crate::BlockEntityRef,
}

/// A batch or a persistent group used to answer `Translucent` last.
/// `TerrainRefused` took over that refusal *and* moved ahead of the range
/// and capacity checks, so translating just the name would swap the tags.
#[derive(horizon_mod_api_macros::Wire)]
pub(crate) enum InstanceError {
    Model(crate::ModelError),
    NonFinite,
    InvalidLight,
    CapacityExceeded,
    Translucent,
}

impl From<&crate::InstanceError> for InstanceError {
    fn from(error: &crate::InstanceError) -> Self {
        use crate::InstanceError as Now;
        match *error {
            Now::Model(error) => Self::Model(error),
            Now::NonFinite => Self::NonFinite,
            Now::InvalidLight => Self::InvalidLight,
            Now::CapacityExceeded => Self::CapacityExceeded,
            Now::TerrainRefused => Self::Translucent,
        }
    }
}

impl From<InstanceError> for crate::InstanceError {
    fn from(error: InstanceError) -> Self {
        match error {
            InstanceError::Model(error) => Self::Model(error),
            InstanceError::NonFinite => Self::NonFinite,
            InstanceError::InvalidLight => Self::InvalidLight,
            InstanceError::CapacityExceeded => Self::CapacityExceeded,
            InstanceError::Translucent => Self::TerrainRefused,
        }
    }
}

#[derive(horizon_mod_api_macros::Wire)]
pub(crate) enum GroupError {
    Stale,
    Model(crate::ModelError),
    NonFinite,
    InvalidLight,
    OutOfRange,
    CapacityExceeded,
    Translucent,
}

impl From<&crate::GroupError> for GroupError {
    fn from(error: &crate::GroupError) -> Self {
        use crate::GroupError as Now;
        match *error {
            Now::Stale => Self::Stale,
            Now::Model(error) => Self::Model(error),
            Now::NonFinite => Self::NonFinite,
            Now::InvalidLight => Self::InvalidLight,
            Now::OutOfRange => Self::OutOfRange,
            Now::CapacityExceeded => Self::CapacityExceeded,
            Now::TerrainRefused => Self::Translucent,
        }
    }
}

impl From<GroupError> for crate::GroupError {
    fn from(error: GroupError) -> Self {
        match error {
            GroupError::Stale => Self::Stale,
            GroupError::Model(error) => Self::Model(error),
            GroupError::NonFinite => Self::NonFinite,
            GroupError::InvalidLight => Self::InvalidLight,
            GroupError::OutOfRange => Self::OutOfRange,
            GroupError::CapacityExceeded => Self::CapacityExceeded,
            GroupError::Translucent => Self::TerrainRefused,
        }
    }
}

/// Up to the SDK of 7ec3f5b46c a special model part always drew a resource
/// model. That SDK was the first to include the display transform.
#[derive(horizon_mod_api_macros::Wire)]
pub(crate) struct SpecialModelPart {
    model: String,
    transform: [f32; 12],
    tints: Vec<u32>,
    #[wire(since = 2, absent = None)]
    item_transform: Option<crate::ItemModelTransform>,
}

impl TryFrom<&crate::SpecialModelPart> for SpecialModelPart {
    type Error = ();

    fn try_from(part: &crate::SpecialModelPart) -> Result<Self, ()> {
        let crate::SpecialPartContent::Model(model) = &part.content else {
            return Err(());
        };
        if part.quads.is_some() {
            return Err(());
        }
        Ok(Self {
            model: model.clone(),
            transform: part.transform,
            tints: part.tints.clone(),
            item_transform: part.item_transform,
        })
    }
}

impl From<SpecialModelPart> for crate::SpecialModelPart {
    fn from(part: SpecialModelPart) -> Self {
        Self {
            content: crate::SpecialPartContent::Model(part.model),
            transform: part.transform,
            tints: part.tints,
            item_transform: part.item_transform,
            quads: None,
        }
    }
}
