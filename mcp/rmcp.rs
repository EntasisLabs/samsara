//! Read job-1 in the disposable test_local.py fixture, using Medousa's SDK version.
use rmcp::{
    ServiceExt,
    model::{CallToolRequestParams, ClientConfig},
    transport::TokioChildProcess,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let mut cmd = tokio::process::Command::new(args.next().expect("Python executable"));
    cmd.args(args);
    let mut client = ClientConfig::default()
        .serve(TokioChildProcess::new(cmd)?)
        .await?;
    let tools = client.list_all_tools().await?;
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "samsara_status");
    let input = serde_json::json!({"run_id":"job-1", "include_failures":true});
    let result = client
        .call_tool(
            CallToolRequestParams::new("samsara_status")
                .with_arguments(input.as_object().unwrap().clone()),
        )
        .await?;
    println!("{}", serde_json::to_string(&result)?);
    client.close().await?;
    Ok(())
}
