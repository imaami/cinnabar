//! Numeric fuel admission for inventory gestures.

use assets::{
    RuntimeEntityAssets,
    item::fuel::{ItemFuel, builtin_item_fuel},
};
use protocol::{ItemRegistryEntry, ItemRegistryVersion};
use std::sync::Arc;

use super::PlayerInventoryLedger;

impl PlayerInventoryLedger {
    /// Installs checked assets once; quick moves the new facts route elsewhere are retired.
    pub fn set_item_fuel_catalog(&mut self, catalog: Arc<RuntimeEntityAssets>) {
        if self
            .fuel_catalog
            .as_ref()
            .is_some_and(|old| Arc::ptr_eq(old, &catalog))
        {
            return;
        }
        self.fuel_catalog = Some(catalog);
        self.refresh_fuel_facts();
        self.retire_rerouted_quick_moves();
        self.refold();
    }

    /// Knows the vanilla fuels from the table that entity assets are compiled from, for a client
    /// that loads no such assets.
    pub fn use_builtin_fuels(&mut self) {
        self.builtin_fuels = true;
        self.refresh_fuel_facts();
    }

    /// Returns the admitted numeric fact without interpreting an item name.
    pub fn item_fuel(&self, network_id: i32) -> ItemFuel {
        self.fuel_facts
            .get(&network_id)
            .copied()
            .unwrap_or_default()
    }

    /// Refreshes fuel decisions only when registry or compiled assets change.
    pub(super) fn refresh_fuel_facts(&mut self) {
        self.fuel_facts = self
            .item_registry
            .as_ref()
            .into_iter()
            .flat_map(|registry| registry.iter())
            .map(|(&id, entry)| {
                let fuel = match &self.fuel_catalog {
                    None if self.builtin_fuels => resolve_with(entry, builtin_item_fuel),
                    catalog => resolve(entry, catalog.as_deref()),
                };
                (id, fuel)
            })
            .collect();
    }
}

/// Resolves a supported session declaration before its compiled compatibility fallback.
pub(super) fn resolve(entry: &ItemRegistryEntry, assets: Option<&RuntimeEntityAssets>) -> ItemFuel {
    resolve_with(entry, |identifier| {
        let key = assets::ItemVisualKey {
            identifier: identifier.into(),
            metadata: 0,
        };
        let visuals = assets.map_or(&[][..], RuntimeEntityAssets::item_visuals);
        visuals
            .binary_search_by(|visual| visual.key.cmp(&key))
            .map(|index| visuals[index].fuel)
            .unwrap_or_default()
    })
}

/// Resolves a supported session declaration before `vanilla` is asked about the identifier.
fn resolve_with(entry: &ItemRegistryEntry, vanilla: impl Fn(&str) -> ItemFuel) -> ItemFuel {
    if matches!(entry.version, ItemRegistryVersion::Unknown(_)) {
        return ItemFuel::Unresolved;
    }
    if let Some(components) = &entry.components {
        if let Some(burn_ticks) = components.fuel_duration_ticks {
            return ItemFuel::Session { burn_ticks };
        }
        if components.fuel_declared {
            return ItemFuel::Unresolved;
        }
    }
    if entry.component_based && !entry.canonical_empty_component_data {
        return ItemFuel::Unresolved;
    }
    vanilla(&entry.identifier)
}

#[cfg(test)]
mod compatibility_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Creates two numeric aliases sharing a name but carrying distinct fuel declarations.
    fn entry(id: i32, ticks: Option<u32>) -> ItemRegistryEntry {
        let mut entry = protocol::vanilla_item_registry()[0].clone();
        entry.network_id = id;
        entry.identifier = Arc::from("custom:oak_planks");
        entry.component_based = true;
        entry.components = Some(Arc::new(protocol::ItemComponents {
            fuel_duration_ticks: ticks,
            ..Default::default()
        }));
        entry
    }

    #[test]
    fn numeric_fuel_aliases_refresh_zero_missing_malformed_and_removed_values() {
        let mut ledger = PlayerInventoryLedger::default();
        ledger.apply_registry(&protocol::ItemRegistryEvent {
            entries: vec![entry(10_001, Some(40)), entry(10_002, Some(0))].into(),
        });
        assert_eq!(ledger.item_fuel(10_001).burn_ticks(), Some(40));
        assert_eq!(ledger.item_fuel(10_002).eligible(), Some(false));
        ledger.apply_registry(&protocol::ItemRegistryEvent {
            entries: vec![entry(10_001, Some(0))].into(),
        });
        assert_eq!(ledger.item_fuel(10_001).eligible(), Some(false));
        assert_eq!(ledger.item_fuel(10_002), ItemFuel::Unresolved);
        let mut malformed = entry(10_001, None);
        Arc::make_mut(malformed.components.as_mut().unwrap()).fuel_declared = true;
        ledger.apply_registry(&protocol::ItemRegistryEvent {
            entries: vec![malformed].into(),
        });
        assert_eq!(ledger.item_fuel(10_001), ItemFuel::Unresolved);
        let mut unsupported = entry(10_001, Some(40));
        unsupported.version = ItemRegistryVersion::Unknown(42);
        assert_eq!(resolve(&unsupported, None), ItemFuel::Unresolved);
        assert_eq!(resolve(&entry(10_001, None), None), ItemFuel::Unresolved);
    }
}
