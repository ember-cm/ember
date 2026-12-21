use ember_inventory::Inventory;
use ember_model::{Map, Node};
use ember_playbook::Play;

use crate::builtins;

pub fn inventory_vars(inventory: &Inventory, host: &str) -> Result<Map, String> {
    let layers = inventory.layers(host).map_err(|error| error.to_string())?;
    let vars = ember_vars::merge(layers).map_err(|error| error.to_string())?;
    no_builtins(vars)
}

pub fn play_vars(inventory: &Inventory, host: &str, play: &Play) -> Result<Map, String> {
    let mut layers: Vec<Node> = play
        .roles
        .iter()
        .filter_map(|role| role.defaults.clone())
        .collect();
    layers.extend(inventory.layers(host).map_err(|error| error.to_string())?);
    layers.extend(play.vars.iter().cloned());
    layers.extend(play.roles.iter().filter_map(|role| role.vars.clone()));
    layers.extend(play.roles.iter().filter_map(|role| role.params.clone()));
    let vars = ember_vars::merge(layers).map_err(|error| error.to_string())?;
    no_builtins(vars)
}

fn no_builtins(vars: Map) -> Result<Map, String> {
    match builtins::NAMES
        .iter()
        .find_map(|name| vars.get(*name).map(|node| (name, node)))
    {
        Some((name, node)) => Err(format!(
            "{}: `{name}` is set by Ember and cannot be defined",
            node.origin
        )),
        None => Ok(vars),
    }
}
