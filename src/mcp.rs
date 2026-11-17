use std::{ffi::OsString, path::PathBuf, sync::Arc};

use rmcp::{
    Json, RoleServer, ServerHandler, ServiceExt,
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{ServerCapabilities, ServerConfig},
    service::RequestContext,
    tool, tool_handler, tool_router,
    transport::{async_rw::AsyncRwTransport, stdio},
};
use rufa::preview::{
    AttachProfile, AttachResult, CaptureFit, CaptureResult, DeriveFit, DeriveResult, Environment,
    EvaluateFits, EvaluateLocalFits, EvaluationResult, Issue, LocalEvaluationResult, Preview,
    ReleaseResult, ReleaseWorkspace,
};

// Eight 4096-byte EFT inputs can expand sixfold under JSON escaping.
const MAX_INPUT_LINE_BYTES: usize = 256 * 1024;

#[derive(Clone)]
struct Server {
    preview: Arc<Preview>,
    tool_router: ToolRouter<Self>,
}

// Schemars emits the tagged enum as `oneOf` without a root type. Every
// variant is an object, so add the root type required by MCP.
fn derive_input_schema() -> Arc<rmcp::model::JsonObject> {
    let mut schema = (*rmcp::handler::server::common::schema_for_type::<DeriveFit>()).clone();
    schema.insert("type".into(), "object".into());
    Arc::new(schema)
}

#[tool_router]
impl Server {
    #[tool(
        description = "Show the engine, supported inputs, metrics, resource_fields, and validation status. Call this tool before you evaluate fits. Use resource_fields to identify the fitting resource values in each result."
    )]
    fn describe_environment(&self) -> Json<Environment> {
        Json(self.preview.describe())
    }

    #[tool(
        description = "Attach a Pyfa profile for read-only access to committed saved data. Supply the absolute local path of its save directory in save_directory. The supported saved-data schema is 51. The result identifies the profile, Pyfa target, schema, and persisted source state. Use the returned profile handle with capture_fit."
    )]
    fn attach_profile(
        &self,
        Parameters(request): Parameters<AttachProfile>,
    ) -> Result<Json<AttachResult>, Json<Issue>> {
        self.preview.attach_profile(request).map(Json).map_err(Json)
    }

    #[tool(
        description = "Capture a committed saved fit and pilot from an attached profile into an immutable workspace revision. Supply the profile handle and numeric fit_id. Omit workspace to create one. The result identifies the workspace, revision, and captured provenance. Use pilots [\"captured\"] in evaluate_fits to use the captured pilot and supported settings. This tool reads persisted profile state."
    )]
    fn capture_fit(
        &self,
        Parameters(request): Parameters<CaptureFit>,
    ) -> Result<Json<CaptureResult>, Json<Issue>> {
        self.preview.capture_fit(request).map(Json).map_err(Json)
    }

    #[tool(
        input_schema = derive_input_schema(),
        description = "Import EFT text or edit a fit revision. For an import, set operation to import and put each EFT fit in inputs. Omit workspace to create one workspace for the batch. An import example is {\"operation\":\"import\",\"inputs\":[\"[Kestrel, Test]\\n\"]}. For an edit, supply the workspace, base revision, and module edits. For example, use {\"operation\":\"edit\",\"workspace\":1,\"base\":1,\"edits\":[{\"edit\":\"set_charge\",\"slot\":\"high\",\"slot_index\":0,\"charge_type_id\":210}]}. This example needs a compatible launcher in the first high slot. Slot positions start at zero. Keep the returned revision IDs for evaluation. Review each issue and correct the affected input."
    )]
    fn derive_fit(
        &self,
        Parameters(request): Parameters<DeriveFit>,
    ) -> Result<Json<DeriveResult>, Json<Issue>> {
        self.preview.derive(request).map(Json).map_err(Json)
    }

    #[tool(
        description = "Compare fit revisions in a workspace. Supply revisions and pilots such as all_0 and all_5. For workspace 1 and revisions 1 and 2, use {\"workspace\":1,\"revisions\":[1,2],\"pilots\":[\"all_0\",\"all_5\"]}. Use captured for a revision with a captured pilot and settings. Each revision and pilot forms a variant. In each complete variant, metrics.resources contains the fields named by describe_environment resource_fields. For example, cpu_tf and powergrid_mw each contain used and available values in that order. Review the outcome and issues for each variant."
    )]
    async fn evaluate_fits(
        &self,
        Parameters(request): Parameters<EvaluateFits>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<EvaluationResult>, Json<Issue>> {
        self.preview
            .evaluate(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(
        description = "Evaluate up to eight typed local fit and pilot candidates. For example use {\"candidates\":[{\"fit\":{\"ship_type_id\":602},\"pilot\":{\"default_skill_level\":5,\"skill_levels\":{}}}]}. Change a fit or pilot to compare alternatives. Uses hisec, fit implants, reload off, spool scale 1 and equal damage weights. Each ordered variant reports the pilot and is complete with metrics or failed with a typed issue. The guarded evaluator covers selected bare hulls and local module, cargo, mode and light-drone families; hull, equipment and state combinations outside its qualified scope return an issue. It supports at most 64 modules per fit."
    )]
    async fn evaluate_local_fits(
        &self,
        Parameters(request): Parameters<EvaluateLocalFits>,
        context: RequestContext<RoleServer>,
    ) -> Result<Json<LocalEvaluationResult>, Json<Issue>> {
        self.preview
            .evaluate_local(request, &context.ct)
            .await
            .map(Json)
            .map_err(Json)
    }

    #[tool(description = "Release the workspace and revision handles when you finish.")]
    fn release_workspace(
        &self,
        Parameters(request): Parameters<ReleaseWorkspace>,
    ) -> Result<Json<ReleaseResult>, Json<Issue>> {
        self.preview.release(request).map(Json).map_err(Json)
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for Server {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_instructions("Use this preview to compare single-ship fits. Call describe_environment for supported coverage. Import EFT fits with derive_fit or attach a profile and capture a committed fit with attach_profile and capture_fit. Use the returned workspace and revisions in evaluate_fits. Use evaluate_local_fits for typed local fits and pilots. Release the workspace when you finish.")
    }
}

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), Box<dyn std::error::Error>> {
    let flag = args.next();
    let path = args.next();
    if flag.as_deref() != Some(std::ffi::OsStr::new("--eve-db"))
        || path.is_none()
        || args.next().is_some()
    {
        return Err("Usage: rufa mcp --eve-db PATH".into());
    }
    let preview = Preview::open(&PathBuf::from(path.unwrap()))?;
    let server = Server {
        preview: Arc::new(preview),
        tool_router: Server::tool_router(),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let (input, output) = stdio();
        let transport = AsyncRwTransport::<RoleServer, _, _>::new(input, output)
            .with_max_line_length(MAX_INPUT_LINE_BYTES);
        match server.serve(transport).await {
            Ok(service) => {
                service.waiting().await?;
            }
            Err(rmcp::service::ServerInitializeError::ConnectionClosed(_)) => {}
            Err(error) => return Err(error.into()),
        }
        Ok(())
    })
}
