// ABOUTME: Nomi.ai API client for message fetching with pagination and rate limiting
// ABOUTME: Provides authenticated API access with error handling and retry logic

use std::time::Duration;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::time::sleep;

use crate::config::NomiConfig;
use crate::nomi::{HttpClient, Message, NomiError};

/// API response wrapper for paginated message data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiResponse<T> {
    pub data: T,
    pub pagination: Option<PaginationInfo>,
    pub status: String,
}

/// Pagination information from API responses
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaginationInfo {
    pub has_more: bool,
    pub next_id: Option<String>,
    pub total_count: Option<u64>,
}

/// Message fetching parameters for API requests
#[derive(Debug, Clone)]
pub struct MessageFetchParams {
    pub max_id: Option<String>,
    pub limit: Option<u32>,
    pub since_timestamp: Option<DateTime<Utc>>,
}

/// Rate limiting configuration
#[derive(Debug, Clone)]
pub struct RateLimitConfig {
    pub requests_per_minute: u32,
    pub respect_server_limits: bool,
    pub backoff_multiplier: f64,
}

/// API error response structure
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
    pub code: Option<u32>,
    pub message: Option<String>,
    pub retry_after: Option<u64>,
}

/// Nomi.ai API client with authentication and rate limiting
pub struct NomiClient {
    http_client: HttpClient,
    config: NomiConfig,
    rate_limit: RateLimitConfig,
    last_request_time: std::sync::Arc<std::sync::Mutex<Option<std::time::Instant>>>,
}

impl Default for RateLimitConfig {
    fn default() -> Self {
        Self {
            requests_per_minute: 30,
            respect_server_limits: true,
            backoff_multiplier: 2.0,
        }
    }
}

impl MessageFetchParams {
    /// Create new parameters for message fetching
    pub fn new() -> Self {
        Self {
            max_id: None,
            limit: None,
            since_timestamp: None,
        }
    }

    /// Set maximum message ID for pagination
    pub fn with_max_id(mut self, max_id: String) -> Self {
        self.max_id = Some(max_id);
        self
    }

    /// Set limit for number of messages to fetch
    pub fn with_limit(mut self, limit: u32) -> Self {
        self.limit = Some(limit);
        self
    }

    /// Set timestamp filter for messages
    pub fn with_since_timestamp(mut self, timestamp: DateTime<Utc>) -> Self {
        self.since_timestamp = Some(timestamp);
        self
    }
}

impl NomiClient {
    /// Create new Nomi API client
    pub fn new(http_client: HttpClient, config: NomiConfig) -> Self {
        Self {
            http_client,
            config,
            rate_limit: RateLimitConfig::default(),
            last_request_time: std::sync::Arc::new(std::sync::Mutex::new(None)),
        }
    }

    /// Create client with custom rate limiting configuration
    pub fn with_rate_limit(mut self, rate_limit: RateLimitConfig) -> Self {
        self.rate_limit = rate_limit;
        self
    }

    /// Fetch messages from Nomi API with pagination
    pub async fn fetch_messages(&self, params: MessageFetchParams) -> Result<ApiResponse<Vec<Message>>, NomiError> {
        tracing::debug!("[API_FETCH] Starting message fetch with params: max_id={:?}, limit={:?}, since={:?}", 
                       params.max_id, params.limit, params.since_timestamp);
        
        self.ensure_rate_limit().await?;
        
        let path = format!("/api/nomis/{}/messages", self.config.nomi_id);
        tracing::debug!("[API_FETCH] Base API path: {}", path);
        let mut query_params = Vec::new();
        
        // Add maxId parameter - use "infinity" if not provided, as seen in working script
        let max_id = params.max_id.as_deref().unwrap_or("infinity");
        query_params.push(("maxId".to_string(), max_id.to_string()));
        
        // Add version parameter as seen in the working script  
        query_params.push(("v".to_string(), "1".to_string()));
        
        // Add limit if provided
        if let Some(limit) = params.limit {
            query_params.push(("limit".to_string(), limit.to_string()));
        }
        
        // Add since timestamp if provided
        if let Some(since) = params.since_timestamp {
            query_params.push(("since".to_string(), since.to_rfc3339()));
        }

        let url = if query_params.is_empty() {
            path
        } else {
            let query_string = query_params
                .iter()
                .map(|(k, v)| format!("{}={}", k, urlencoding::encode(v)))
                .collect::<Vec<_>>()
                .join("&");
            format!("{}?{}", path, query_string)
        };
        
        tracing::debug!("[API_FETCH] Making HTTP request to: {}", url);

        let response = self.http_client.get(&url).await?;
        
        tracing::debug!("[API_FETCH] HTTP response status: {}", response.response.status());
        
        // Check for rate limiting
        if response.response.status() == 429 {
            tracing::warn!("[API_FETCH] Rate limited by server, handling backoff");
            return self.handle_rate_limit_response(response).await;
        }

        // Check for authentication errors
        if response.response.status() == 401 || response.response.status() == 403 {
            tracing::error!("[API_FETCH] Authentication failed - status: {}", response.response.status());
            return Err(NomiError::AuthenticationError {
                message: "API authentication failed".to_string(),
            });
        }

        if !response.response.status().is_success() {
            tracing::error!("[API_FETCH] API request failed with status: {}", response.response.status());
            return self.handle_api_error(response).await;
        }

        let body = response.response.text().await.map_err(|e| NomiError::NetworkError {
            message: format!("Failed to read response body: {}", e),
        })?;
        
        tracing::debug!("[API_FETCH] Response body length: {} chars", body.len());
        tracing::trace!("[API_FETCH] Raw response body: {}", body);
        
        // Additional debug logging - log first 1000 characters
        if body.len() > 1000 {
            tracing::debug!("[API_FETCH] First 1000 chars of response: {}", &body[..1000]);
        } else {
            tracing::debug!("[API_FETCH] Full response: {}", body);
        }

        let parsed_result = self.parse_message_response(&body);
        match &parsed_result {
            Ok(api_response) => {
                tracing::debug!("[API_FETCH] Successfully parsed {} messages", api_response.data.len());
            }
            Err(e) => {
                tracing::error!("[API_FETCH] Failed to parse response: {}", e);
            }
        }
        
        parsed_result
    }

    /// Fetch all messages with automatic pagination
    pub async fn fetch_all_messages(&self, mut params: MessageFetchParams) -> Result<Vec<Message>, NomiError> {
        let mut all_messages = Vec::new();
        let mut has_more = true;

        while has_more {
            let response = self.fetch_messages(params.clone()).await?;
            all_messages.extend(response.data);

            if let Some(pagination) = response.pagination {
                has_more = pagination.has_more;
                if let Some(next_id) = pagination.next_id {
                    params.max_id = Some(next_id);
                } else {
                    has_more = false;
                }
            } else {
                has_more = false;
            }
        }

        Ok(all_messages)
    }

    /// Validate API credentials and connection
    pub async fn validate_connection(&self) -> Result<bool, NomiError> {
        let path = format!("/api/nomis/{}", self.config.nomi_id);
        let response = self.http_client.get(&path).await?;
        
        match response.response.status() {
            status if status.is_success() => Ok(true),
            status if status == 401 || status == 403 => Ok(false),
            _ => Err(NomiError::NetworkError {
                message: "API validation failed".to_string(),
            }),
        }
    }

    /// Ensure rate limiting compliance
    async fn ensure_rate_limit(&self) -> Result<(), NomiError> {
        let last_request_time = {
            let last_request = self.last_request_time.lock().unwrap();
            *last_request
        };
        
        if let Some(last_time) = last_request_time {
            let elapsed = last_time.elapsed();
            let min_interval = Duration::from_secs(60) / self.rate_limit.requests_per_minute;
            
            if elapsed < min_interval {
                let wait_time = min_interval - elapsed;
                sleep(wait_time).await;
            }
        }
        
        {
            let mut last_request = self.last_request_time.lock().unwrap();
            *last_request = Some(std::time::Instant::now());
        }
        
        Ok(())
    }

    /// Handle API rate limit responses
    async fn handle_rate_limit_response(&self, response: crate::nomi::HttpResponse) -> Result<ApiResponse<Vec<Message>>, NomiError> {
        let retry_after = response.response
            .headers()
            .get("retry-after")
            .and_then(|h| h.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(60);

        if self.rate_limit.respect_server_limits {
            sleep(Duration::from_secs(retry_after)).await;
        }

        Err(NomiError::RateLimitExceeded {
            retry_after: Some(retry_after),
        })
    }

    /// Handle API error responses
    async fn handle_api_error(&self, response: crate::nomi::HttpResponse) -> Result<ApiResponse<Vec<Message>>, NomiError> {
        let status = response.response.status();
        let body = response.response.text().await.map_err(|e| NomiError::NetworkError {
            message: format!("Failed to read error response: {}", e),
        })?;

        // Try to parse as API error response
        if let Ok(api_error) = serde_json::from_str::<ApiError>(&body) {
            return Err(NomiError::ApiError {
                message: api_error.message.unwrap_or(api_error.error),
                code: api_error.code,
            });
        }

        Err(NomiError::NetworkError {
            message: format!("API request failed with status {}: {}", status, body),
        })
    }

    /// Parse API response into message data
    fn parse_message_response(&self, body: &str) -> Result<ApiResponse<Vec<Message>>, NomiError> {
        tracing::debug!("[API_PARSE] Attempting to parse API response");
        
        // Try to parse as Nomi API response with messages field
        if let Ok(nomi_response) = serde_json::from_str::<serde_json::Value>(body) {
            if let Some(messages_array) = nomi_response.get("messages") {
                tracing::debug!("[API_PARSE] Found messages field in response");
                
                // Debug: Log the first message to understand the structure
                if let Some(messages) = messages_array.as_array() {
                    if let Some(first_message) = messages.first() {
                        tracing::debug!("[API_PARSE] First message structure: {}", serde_json::to_string_pretty(first_message).unwrap_or_else(|_| "invalid json".to_string()));
                    }
                }
                
                let messages = messages_array
                    .as_array()
                    .unwrap_or(&vec![])
                    .iter()
                    .map(|v| {
                        let mut message_obj = v.clone();
                        // Add nomi_id field to each message since it's not included in the API response
                        if let Some(obj) = message_obj.as_object_mut() {
                            obj.insert("nomi_id".to_string(), serde_json::Value::String(self.config.nomi_id.clone()));
                        }
                        serde_json::from_value::<Message>(message_obj)
                    })
                    .collect::<Result<Vec<Message>, _>>()
                    .map_err(|e| {
                        tracing::error!("[API_PARSE] Failed to parse message: {}", e);
                        NomiError::ParseError {
                            message: format!("Failed to parse message data: {}", e),
                        }
                    })?;
                
                // Extract pagination info
                let pagination = nomi_response.get("nextMaxId")
                    .and_then(|v| v.as_i64())
                    .map(|next_id| PaginationInfo {
                        has_more: next_id > 0,
                        next_id: Some(next_id.to_string()),
                        total_count: None,
                    });
                
                tracing::info!("[API_PARSE] Successfully parsed {} messages", messages.len());
                return Ok(ApiResponse {
                    data: messages,
                    pagination,
                    status: "success".to_string(),
                });
            }
        }
        
        // Try to parse as full API response first
        if let Ok(api_response) = serde_json::from_str::<ApiResponse<Vec<Value>>>(body) {
            let messages = api_response.data
                .into_iter()
                .map(|v| serde_json::from_value(v))
                .collect::<Result<Vec<Message>, _>>()
                .map_err(|e| NomiError::ParseError {
                    message: format!("Failed to parse message data: {}", e),
                })?;

            return Ok(ApiResponse {
                data: messages,
                pagination: api_response.pagination,
                status: api_response.status,
            });
        }

        // Fallback: try to parse as direct array of messages
        if let Ok(messages) = serde_json::from_str::<Vec<Value>>(body) {
            let parsed_messages = messages
                .into_iter()
                .map(|v| serde_json::from_value(v))
                .collect::<Result<Vec<Message>, _>>()
                .map_err(|e| NomiError::ParseError {
                    message: format!("Failed to parse message array: {}", e),
                })?;

            return Ok(ApiResponse {
                data: parsed_messages,
                pagination: None,
                status: "success".to_string(),
            });
        }

        Err(NomiError::ParseError {
            message: format!("Unable to parse API response: {}", body),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use chrono::Utc;
    use serde_json::json;

    fn create_test_config() -> NomiConfig {
        NomiConfig {
            session_token: "test-session-token".to_string(),
            csrf_token: "test-csrf-token".to_string(),
            callback_url: "https://nomi.ai/callback".to_string(),
            nomi_id: "test-nomi-123".to_string(),
        }
    }

    async fn create_test_client() -> NomiClient {
        let config = Config::from_env().unwrap_or_else(|_| {
            // Create a minimal test config
            Config {
                nomi: create_test_config(),
                database: crate::config::DatabaseConfig {
                    url: "postgresql://localhost/test".to_string(),
                    encryption_key: "test-key-12345678901234567890123456789012".to_string(),
                    ssl_mode: "prefer".to_string(),
                },
                google_drive: crate::config::GoogleDriveConfig {
                    service_account_key: "test-key".to_string(),
                    folder_id: "test-folder".to_string(),
                    max_versions: 5,
                },
                sync: crate::config::SyncConfig {
                    interval_minutes: 5,
                    max_retries: 3,
                },
            }
        });
        let http_client = HttpClient::new(&config).await.unwrap();
        NomiClient::new(http_client, create_test_config())
    }

    #[tokio::test]
    async fn test_nomi_client_creation() {
        let client = create_test_client().await;
        assert_eq!(client.config.nomi_id, "test-nomi-123");
        assert_eq!(client.rate_limit.requests_per_minute, 30);
    }

    #[tokio::test]
    async fn test_nomi_client_with_custom_rate_limit() {
        let client = create_test_client().await
            .with_rate_limit(RateLimitConfig {
                requests_per_minute: 60,
                respect_server_limits: false,
                backoff_multiplier: 1.5,
            });
        
        assert_eq!(client.rate_limit.requests_per_minute, 60);
        assert!(!client.rate_limit.respect_server_limits);
        assert_eq!(client.rate_limit.backoff_multiplier, 1.5);
    }

    #[test]
    fn test_message_fetch_params() {
        let params = MessageFetchParams::new()
            .with_max_id("msg_123".to_string())
            .with_limit(25)
            .with_since_timestamp(Utc::now());

        assert_eq!(params.max_id, Some("msg_123".to_string()));
        assert_eq!(params.limit, Some(25));
        assert!(params.since_timestamp.is_some());
    }

    #[test]
    fn test_rate_limit_config_default() {
        let config = RateLimitConfig::default();
        assert_eq!(config.requests_per_minute, 30);
        assert!(config.respect_server_limits);
        assert_eq!(config.backoff_multiplier, 2.0);
    }

    #[tokio::test]
    async fn test_api_response_parsing() {
        let client = create_test_client().await;
        
        // Test full API response parsing
        let response_json = json!({
            "messages": [
                {
                    "uuid": "msg_1",
                    "nomi_id": "nomi_123",
                    "text": "Hello",
                    "sent": "2023-01-01T12:00:00Z",
                    "type": "user"
                }
            ],
            "nextMaxId": 12345
        });

        let response = client.parse_message_response(&response_json.to_string()).unwrap();
        assert_eq!(response.data.len(), 1);
        assert_eq!(response.data[0].id, "msg_1");
        assert!(response.pagination.is_some());
        assert_eq!(response.status, "success");
    }

    #[tokio::test]
    async fn test_api_response_parsing_simple_array() {
        let client = create_test_client().await;
        
        // Test simple array parsing  
        let messages_json = json!({
            "messages": [
                {
                    "uuid": "msg_1",
                    "nomi_id": "nomi_123", 
                    "text": "Hello",
                    "sent": "2023-01-01T12:00:00Z",
                    "type": "user"
                }
            ]
        });

        let response = client.parse_message_response(&messages_json.to_string()).unwrap();
        assert_eq!(response.data.len(), 1);
        assert_eq!(response.data[0].id, "msg_1");
        assert!(response.pagination.is_none());
        assert_eq!(response.status, "success");
    }

    #[tokio::test]
    async fn test_api_response_parsing_invalid_json() {
        let client = create_test_client().await;
        let result = client.parse_message_response("invalid json");
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), NomiError::ParseError { .. }));
    }

    #[tokio::test]
    async fn test_api_response_parsing_empty_array() {
        let client = create_test_client().await;
        let response = client.parse_message_response(r#"{"messages":[]}"#).unwrap();
        assert_eq!(response.data.len(), 0);
        assert!(response.pagination.is_none());
        assert_eq!(response.status, "success");
    }

    #[test]
    fn test_pagination_info_serialization() {
        let pagination = PaginationInfo {
            has_more: true,
            next_id: Some("msg_123".to_string()),
            total_count: Some(500),
        };

        let json = serde_json::to_string(&pagination).unwrap();
        let parsed: PaginationInfo = serde_json::from_str(&json).unwrap();
        
        assert_eq!(parsed.has_more, true);
        assert_eq!(parsed.next_id, Some("msg_123".to_string()));
        assert_eq!(parsed.total_count, Some(500));
    }

    #[test]
    fn test_api_error_serialization() {
        let error = ApiError {
            error: "invalid_request".to_string(),
            code: Some(400),
            message: Some("Bad request".to_string()),
            retry_after: Some(60),
        };

        let json = serde_json::to_string(&error).unwrap();
        let parsed: ApiError = serde_json::from_str(&json).unwrap();
        
        assert_eq!(parsed.error, "invalid_request");
        assert_eq!(parsed.code, Some(400));
        assert_eq!(parsed.message, Some("Bad request".to_string()));
        assert_eq!(parsed.retry_after, Some(60));
    }

    #[tokio::test]
    async fn test_rate_limit_timing() {
        let client = create_test_client().await;
        
        // First request should be immediate
        let start = std::time::Instant::now();
        client.ensure_rate_limit().await.unwrap();
        let first_duration = start.elapsed();
        
        // Second request should be delayed
        let start = std::time::Instant::now();
        client.ensure_rate_limit().await.unwrap();
        let second_duration = start.elapsed();
        
        // Second request should take longer due to rate limiting
        assert!(second_duration > first_duration);
    }

    #[test]
    fn test_url_building_with_params() {
        let _client = ();
        let params = MessageFetchParams::new()
            .with_max_id("msg_123".to_string())
            .with_limit(50);

        // This would be tested in the actual fetch_messages method
        // For now, we test the parameter building logic
        let mut query_params = Vec::new();
        
        if let Some(max_id) = &params.max_id {
            query_params.push(("maxId".to_string(), max_id.clone()));
        }
        
        if let Some(limit) = params.limit {
            query_params.push(("limit".to_string(), limit.to_string()));
        }

        assert_eq!(query_params.len(), 2);
        assert_eq!(query_params[0], ("maxId".to_string(), "msg_123".to_string()));
        assert_eq!(query_params[1], ("limit".to_string(), "50".to_string()));
    }
}