//! Prints the OpenAPI description, from which the web UI's types are generated.

fn main() -> Result<(), serde_json::Error> {
    println!("{}", serde_json::to_string_pretty(&mocknet_api::openapi())?);
    Ok(())
}
