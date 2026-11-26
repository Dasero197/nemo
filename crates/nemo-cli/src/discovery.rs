use clap::CommandFactory as _;
use crate::presentation::{PresentationTree, TreeNode};
use super::{Cli, PresentationBadge, PresentationModel};

pub(crate) fn discover_command(command: &clap::Command) -> serde_json::Value {
    let arguments = command
        .get_arguments()
        .map(|argument| {
            let long = argument.get_long().map(ToString::to_string);
            let short = argument.get_short().map(|value| value.to_string());
            let default_values = argument
                .get_default_values()
                .iter()
                .map(|value| value.to_string_lossy().into_owned())
                .collect::<Vec<_>>();
            serde_json::json!({
                "id": argument.get_id().as_str(),
                "name": argument.get_long().map(ToString::to_string)
                    .or_else(|| argument.get_short().map(|value| value.to_string()))
                    .unwrap_or_else(|| argument.get_id().to_string()),
                "long": long,
                "short": short,
                "description": argument.get_help().map(ToString::to_string),
                "required": argument.is_required_set(),
                "default_values": default_values,
            })
        })
        .collect::<Vec<_>>();

    let subcommands = command.get_subcommands().map(discover_command).collect::<Vec<_>>();

    serde_json::json!({
        "name": command.get_name(),
        "description": command.get_about().map(ToString::to_string),
        "arguments": arguments,
        "subcommands": subcommands,
    })
}

pub(crate) fn discover_cli_tree(filter: Option<&str>) -> serde_json::Value {
    let command = Cli::command();
    if let Some(filter) = filter {
        if let Some(found) =
            command.get_subcommands().find(|candidate| candidate.get_name() == filter)
        {
            return discover_command(found);
        }
        return serde_json::json!({
            "name": "nemo",
            "error": format!("commande inconnue : {filter}"),
            "arguments": [],
            "subcommands": [],
        });
    }
    discover_command(&command)
}

/// Construit la découverte de la CLI comme un modèle partagé.
///
/// Le même modèle alimente Pretty et JSON ; aucune branche ne réalise son propre rendu.
pub(crate) fn discovery_presentation_model(
    discovery: &serde_json::Value,
) -> PresentationModel {
    let mut model = PresentationModel::with_title("Découverte de la CLI Nemo")
        .with_data(discovery.clone());

    if let Some(error) = discovery.get("error").and_then(serde_json::Value::as_str) {
        model = model.with_badge(PresentationBadge::warning("Commande inconnue"));
        model.add_paragraph(error.to_owned());
        return model;
    }

    let mut tree = PresentationTree::new();
    tree.add_root(command_tree_node(discovery));
    model.add_tree(tree);
    model
}

fn command_tree_node(command: &serde_json::Value) -> TreeNode {
    let name = command
        .get("name")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("commande inconnue");
    let mut node = TreeNode::new(name);

    if let Some(description) = command
        .get("description")
        .and_then(serde_json::Value::as_str)
        .filter(|description| !description.is_empty())
    {
        node.add_child(TreeNode::new(format!("Description : {description}")));
    }

    if let Some(arguments) = command
        .get("arguments")
        .and_then(serde_json::Value::as_array)
        .filter(|arguments| !arguments.is_empty())
    {
        let mut argument_group = TreeNode::new("Arguments");
        for argument in arguments {
            let name = argument
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("argument");
            let long = argument.get("long").and_then(serde_json::Value::as_str);
            let short = argument.get("short").and_then(serde_json::Value::as_str);
            let required = argument
                .get("required")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false);
            let label = match (long, short) {
                (Some(long), Some(short)) => format!("--{long}, -{short}"),
                (Some(long), None) => format!("--{long}"),
                (None, Some(short)) => format!("-{short}"),
                (None, None) if required => format!("<{name}>"),
                (None, None) => format!("[{name}]"),
            };
            let mut argument_node = TreeNode::new(label);
            if required {
                argument_node = argument_node.with_badge(PresentationBadge::warning("requis"));
            }
            if let Some(description) = argument
                .get("description")
                .and_then(serde_json::Value::as_str)
                .filter(|description| !description.is_empty())
            {
                argument_node.add_child(TreeNode::new(description.to_owned()));
            }
            if let Some(defaults) = argument
                .get("default_values")
                .and_then(serde_json::Value::as_array)
                .filter(|defaults| !defaults.is_empty())
            {
                let values = defaults
                    .iter()
                    .filter_map(serde_json::Value::as_str)
                    .collect::<Vec<_>>()
                    .join(", ");
                if !values.is_empty() {
                    argument_node.add_child(TreeNode::new(format!("Défaut : {values}")));
                }
            }
            argument_group.add_child(argument_node);
        }
        node.add_child(argument_group);
    }

    if let Some(subcommands) = command
        .get("subcommands")
        .and_then(serde_json::Value::as_array)
        .filter(|subcommands| !subcommands.is_empty())
    {
        let mut subcommand_group = TreeNode::new("Commandes");
        for subcommand in subcommands {
            subcommand_group.add_child(command_tree_node(subcommand));
        }
        node.add_child(subcommand_group);
    }

    node
}
