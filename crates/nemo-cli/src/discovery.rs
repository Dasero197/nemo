use clap::CommandFactory as _;
use super::Cli;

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

pub(crate) fn print_discovery_pretty(discovery: &serde_json::Value) {
    fn visit(value: &serde_json::Value, depth: usize) {
        let name = value["name"].as_str().unwrap_or("?");
        println!("{}{}", "  ".repeat(depth), name);
        if let Some(description) = value["description"].as_str().filter(|text| !text.is_empty()) {
            println!("{}  {}", "  ".repeat(depth), description);
        }
        if let Some(arguments) = value["arguments"].as_array() {
            for argument in arguments {
                let name = argument["name"].as_str().unwrap_or("?");
                let description = argument["description"].as_str().unwrap_or("");
                let default = argument["default_values"]
                    .as_array()
                    .and_then(|values| values.first())
                    .and_then(|value| value.as_str());
                let suffix =
                    default.map_or_else(String::new, |value| format!(" (défaut: {value})"));
                println!("{}  --{}", "  ".repeat(depth), name);
                if !description.is_empty() {
                    println!("{}    {}{}", "  ".repeat(depth), description, suffix);
                }
            }
        }
        if let Some(subcommands) = value["subcommands"].as_array() {
            for subcommand in subcommands {
                visit(subcommand, depth + 1);
            }
        }
    }
    visit(discovery, 0);
}

