use crate::modules::deepseek_harness_usage::{
    self, DeepSeekHarnessBundleResponse, DeepSeekHarnessQueryRequest, DeepSeekHarnessUsageSettings,
    DeepSeekSessionDetailResponse,
};

#[tauri::command]
pub async fn deepseek_harness_query_usage(
    query: Option<DeepSeekHarnessQueryRequest>,
) -> Result<DeepSeekHarnessBundleResponse, String> {
    tokio::task::spawn_blocking(move || deepseek_harness_usage::query_usage(query))
        .await
        .map_err(|e| format!("DeepSeek Harness usage query task failed: {e}"))?
}

#[tauri::command]
pub async fn deepseek_harness_sync_usage(
    rebuild: Option<bool>,
    query: Option<DeepSeekHarnessQueryRequest>,
) -> Result<DeepSeekHarnessBundleResponse, String> {
    tokio::task::spawn_blocking(move || {
        deepseek_harness_usage::sync_usage(rebuild.unwrap_or(false), query)
    })
    .await
    .map_err(|e| format!("DeepSeek Harness usage sync task failed: {e}"))?
}

#[tauri::command]
pub async fn deepseek_harness_get_session_detail(
    session_id: String,
) -> Result<DeepSeekSessionDetailResponse, String> {
    tokio::task::spawn_blocking(move || deepseek_harness_usage::get_session_detail(&session_id))
        .await
        .map_err(|e| format!("DeepSeek Harness session detail task failed: {e}"))?
}

#[tauri::command]
pub async fn deepseek_harness_get_usage_settings() -> Result<DeepSeekHarnessUsageSettings, String> {
    tokio::task::spawn_blocking(deepseek_harness_usage::get_settings)
        .await
        .map_err(|e| format!("DeepSeek Harness usage settings task failed: {e}"))?
}

#[tauri::command]
pub async fn deepseek_harness_set_usage_data_dir(
    custom_dir: Option<String>,
    query: Option<DeepSeekHarnessQueryRequest>,
) -> Result<DeepSeekHarnessBundleResponse, String> {
    tokio::task::spawn_blocking(move || {
        deepseek_harness_usage::set_custom_data_dir(custom_dir, query)
    })
    .await
    .map_err(|e| format!("DeepSeek Harness set data dir task failed: {e}"))?
}
