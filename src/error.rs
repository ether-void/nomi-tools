// ABOUTME: Error recovery and resilience system for handling failures gracefully
// ABOUTME: Provides retry mechanisms, circuit breakers, and recovery strategies for critical operations

use std::time::{Duration, Instant};
use std::future::Future;
use tokio::time::sleep;
use tracing::{warn, error, debug, info};
use thiserror::Error;
use serde::{Deserialize, Serialize};

/// Error recovery configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecoveryConfig {
    /// Maximum number of retry attempts
    pub max_retries: u32,
    /// Initial delay between retries
    pub initial_delay: Duration,
    /// Maximum delay between retries
    pub max_delay: Duration,
    /// Exponential backoff multiplier
    pub backoff_multiplier: f64,
    /// Jitter factor to avoid thundering herd
    pub jitter_factor: f64,
    /// Circuit breaker failure threshold
    pub circuit_breaker_threshold: u32,
    /// Circuit breaker timeout before retrying
    pub circuit_breaker_timeout: Duration,
}

impl Default for RecoveryConfig {
    fn default() -> Self {
        Self {
            max_retries: 3,
            initial_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(30),
            backoff_multiplier: 2.0,
            jitter_factor: 0.1,
            circuit_breaker_threshold: 5,
            circuit_breaker_timeout: Duration::from_secs(60),
        }
    }
}

/// Error recovery errors
#[derive(Debug, Error)]
pub enum RecoveryError {
    #[error("Operation failed after {attempts} attempts: {source}")]
    MaxRetriesExceeded { attempts: u32, source: Box<dyn std::error::Error + Send + Sync> },
    
    #[error("Circuit breaker is open, operation blocked")]
    CircuitBreakerOpen,
    
    #[error("Operation timeout after {duration:?}")]
    OperationTimeout { duration: Duration },
    
    #[error("Recovery strategy failed: {reason}")]
    RecoveryFailed { reason: String },
}

/// Retry strategy for different types of operations
#[derive(Debug, Clone)]
pub enum RetryStrategy {
    /// Fixed delay between retries
    Fixed(Duration),
    /// Exponential backoff with jitter
    ExponentialBackoff {
        initial: Duration,
        max: Duration,
        multiplier: f64,
        jitter: f64,
    },
    /// Linear backoff
    Linear {
        initial: Duration,
        increment: Duration,
        max: Duration,
    },
}

impl RetryStrategy {
    /// Calculate delay for the given attempt number
    pub fn delay(&self, attempt: u32) -> Duration {
        match self {
            RetryStrategy::Fixed(duration) => *duration,
            RetryStrategy::ExponentialBackoff { initial, max, multiplier, jitter } => {
                let base_delay = initial.as_millis() as f64 * multiplier.powi(attempt as i32);
                let jitter_amount = base_delay * jitter * (rand::random::<f64>() - 0.5);
                let total_delay = base_delay + jitter_amount;
                Duration::from_millis((total_delay as u64).min(max.as_millis() as u64))
            }
            RetryStrategy::Linear { initial, increment, max } => {
                let delay = initial.as_millis() + (increment.as_millis() * attempt as u128);
                Duration::from_millis((delay as u64).min(max.as_millis() as u64))
            }
        }
    }
}

/// Circuit breaker states
#[derive(Debug, Clone, PartialEq)]
pub enum CircuitState {
    Closed,
    Open { opened_at: Instant },
    HalfOpen,
}

/// Circuit breaker for protecting against cascading failures
#[derive(Debug)]
pub struct CircuitBreaker {
    state: CircuitState,
    failure_count: u32,
    threshold: u32,
    timeout: Duration,
    last_failure: Option<Instant>,
}

impl CircuitBreaker {
    /// Create a new circuit breaker
    pub fn new(threshold: u32, timeout: Duration) -> Self {
        Self {
            state: CircuitState::Closed,
            failure_count: 0,
            threshold,
            timeout,
            last_failure: None,
        }
    }

    /// Check if operation is allowed
    pub fn can_execute(&mut self) -> bool {
        match &self.state {
            CircuitState::Closed => true,
            CircuitState::Open { opened_at } => {
                if opened_at.elapsed() > self.timeout {
                    debug!("Circuit breaker transitioning to half-open");
                    self.state = CircuitState::HalfOpen;
                    true
                } else {
                    false
                }
            }
            CircuitState::HalfOpen => true,
        }
    }

    /// Record a successful operation
    pub fn record_success(&mut self) {
        match self.state {
            CircuitState::HalfOpen => {
                info!("Circuit breaker closing after successful operation");
                self.state = CircuitState::Closed;
                self.failure_count = 0;
                self.last_failure = None;
            }
            CircuitState::Closed => {
                // Reset failure count on success
                if self.failure_count > 0 {
                    debug!("Resetting failure count after success");
                    self.failure_count = 0;
                    self.last_failure = None;
                }
            }
            CircuitState::Open { .. } => {
                // Should not happen, but handle gracefully
                warn!("Received success while circuit breaker is open");
            }
        }
    }

    /// Record a failed operation
    pub fn record_failure(&mut self) {
        self.failure_count += 1;
        self.last_failure = Some(Instant::now());

        match self.state {
            CircuitState::Closed => {
                if self.failure_count >= self.threshold {
                    warn!("Circuit breaker opening after {} failures", self.failure_count);
                    self.state = CircuitState::Open { opened_at: Instant::now() };
                }
            }
            CircuitState::HalfOpen => {
                warn!("Circuit breaker re-opening after failure in half-open state");
                self.state = CircuitState::Open { opened_at: Instant::now() };
            }
            CircuitState::Open { .. } => {
                // Already open, just update failure count
            }
        }
    }

    /// Get current state
    pub fn state(&self) -> &CircuitState {
        &self.state
    }

    /// Get failure count
    pub fn failure_count(&self) -> u32 {
        self.failure_count
    }
}

/// Retry executor for running operations with retry logic
pub struct RetryExecutor {
    config: RecoveryConfig,
    circuit_breaker: Option<CircuitBreaker>,
}

impl RetryExecutor {
    /// Create a new retry executor
    pub fn new(config: RecoveryConfig) -> Self {
        let circuit_breaker = Some(CircuitBreaker::new(
            config.circuit_breaker_threshold,
            config.circuit_breaker_timeout,
        ));

        Self {
            config,
            circuit_breaker,
        }
    }

    /// Create a retry executor without circuit breaker
    pub fn without_circuit_breaker(config: RecoveryConfig) -> Self {
        Self {
            config,
            circuit_breaker: None,
        }
    }

    /// Execute operation with retry logic
    pub async fn execute<F, Fut, T, E>(&mut self, operation: F) -> Result<T, RecoveryError>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<T, E>>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let strategy = RetryStrategy::ExponentialBackoff {
            initial: self.config.initial_delay,
            max: self.config.max_delay,
            multiplier: self.config.backoff_multiplier,
            jitter: self.config.jitter_factor,
        };

        let mut last_error: Option<E> = None;

        for attempt in 0..=self.config.max_retries {
            // Check circuit breaker
            if let Some(ref mut cb) = self.circuit_breaker {
                if !cb.can_execute() {
                    return Err(RecoveryError::CircuitBreakerOpen);
                }
            }

            debug!("Executing operation, attempt {}/{}", attempt + 1, self.config.max_retries + 1);

            match operation().await {
                Ok(result) => {
                    if let Some(ref mut cb) = self.circuit_breaker {
                        cb.record_success();
                    }
                    if attempt > 0 {
                        info!("Operation succeeded after {} attempts", attempt + 1);
                    }
                    return Ok(result);
                }
                Err(err) => {
                    if let Some(ref mut cb) = self.circuit_breaker {
                        cb.record_failure();
                    }

                    warn!("Operation failed on attempt {}: {}", attempt + 1, err);
                    last_error = Some(err);

                    // Don't delay after the last attempt
                    if attempt < self.config.max_retries {
                        let delay = strategy.delay(attempt);
                        debug!("Waiting {:?} before retry", delay);
                        sleep(delay).await;
                    }
                }
            }
        }

        let source = last_error.unwrap();
        Err(RecoveryError::MaxRetriesExceeded {
            attempts: self.config.max_retries + 1,
            source: Box::new(source),
        })
    }

    /// Execute operation with timeout
    pub async fn execute_with_timeout<F, Fut, T, E>(
        &mut self,
        operation: F,
        timeout: Duration,
    ) -> Result<T, RecoveryError>
    where
        F: Fn() -> Fut,
        Fut: Future<Output = Result<T, E>>,
        E: std::error::Error + Send + Sync + 'static,
    {
        let start = Instant::now();
        
        match tokio::time::timeout(timeout, self.execute(operation)).await {
            Ok(result) => result,
            Err(_) => Err(RecoveryError::OperationTimeout { 
                duration: start.elapsed() 
            }),
        }
    }

    /// Get circuit breaker state if available
    pub fn circuit_breaker_state(&self) -> Option<&CircuitState> {
        self.circuit_breaker.as_ref().map(|cb| cb.state())
    }
}

/// Recovery strategies for different types of failures
pub trait RecoveryStrategy {
    type Context;
    type Error;

    /// Attempt to recover from a failure
    fn recover(&self, context: &Self::Context, error: &Self::Error) -> impl Future<Output = Result<(), RecoveryError>>;
}

/// Database connection recovery strategy
pub struct DatabaseRecoveryStrategy {
    max_pool_reconnects: u32,
    connection_timeout: Duration,
}

impl DatabaseRecoveryStrategy {
    pub fn new(max_pool_reconnects: u32, connection_timeout: Duration) -> Self {
        Self {
            max_pool_reconnects,
            connection_timeout,
        }
    }
}

impl RecoveryStrategy for DatabaseRecoveryStrategy {
    type Context = crate::database::DatabaseConnection;
    type Error = crate::database::DatabaseError;

    async fn recover(&self, context: &Self::Context, error: &Self::Error) -> Result<(), RecoveryError> {
        match error {
            crate::database::DatabaseError::ConnectionFailed { .. } => {
                info!("Attempting database connection recovery");
                
                for attempt in 1..=self.max_pool_reconnects {
                    debug!("Database reconnection attempt {}/{}", attempt, self.max_pool_reconnects);
                    
                    match tokio::time::timeout(
                        self.connection_timeout,
                        context.health_check()
                    ).await {
                        Ok(Ok(_)) => {
                            info!("Database connection recovered successfully");
                            return Ok::<(), RecoveryError>(());
                        }
                        Ok(Err(e)) => {
                            warn!("Database reconnection attempt {} failed: {}", attempt, e);
                        }
                        Err(_) => {
                            warn!("Database reconnection attempt {} timed out", attempt);
                        }
                    }
                    
                    if attempt < self.max_pool_reconnects {
                        sleep(Duration::from_secs(2 * attempt as u64)).await;
                    }
                }
                
                Err(RecoveryError::RecoveryFailed {
                    reason: format!("Failed to recover database connection after {} attempts", self.max_pool_reconnects)
                })
            }
            _ => {
                // For other database errors, no specific recovery strategy
                Ok::<(), RecoveryError>(())
            }
        }
    }
}

/// API connection recovery strategy
pub struct ApiRecoveryStrategy {
    connection_timeout: Duration,
}

impl ApiRecoveryStrategy {
    pub fn new(connection_timeout: Duration) -> Self {
        Self { connection_timeout }
    }
}

impl RecoveryStrategy for ApiRecoveryStrategy {
    type Context = crate::nomi::NomiClient;
    type Error = crate::nomi::NomiError;

    async fn recover(&self, context: &Self::Context, error: &Self::Error) -> Result<(), RecoveryError> {
        match error {
            crate::nomi::NomiError::NetworkError { .. } | 
            crate::nomi::NomiError::ConnectionError { .. } => {
                info!("Attempting API connection recovery");
                
                match tokio::time::timeout(
                    self.connection_timeout,
                    context.validate_connection()
                ).await {
                    Ok(Ok(true)) => {
                        info!("API connection recovered successfully");
                        Ok::<(), RecoveryError>(())
                    }
                    Ok(Ok(false)) => {
                        Err(RecoveryError::RecoveryFailed {
                            reason: "API connection validation failed".to_string()
                        })
                    }
                    Ok(Err(e)) => {
                        Err(RecoveryError::RecoveryFailed {
                            reason: format!("API connection recovery failed: {}", e)
                        })
                    }
                    Err(_) => {
                        Err(RecoveryError::RecoveryFailed {
                            reason: "API connection recovery timed out".to_string()
                        })
                    }
                }
            }
            _ => {
                // For other API errors, no specific recovery strategy
                Ok::<(), RecoveryError>(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::sleep;

    #[test]
    fn test_retry_strategy_fixed() {
        let strategy = RetryStrategy::Fixed(Duration::from_millis(100));
        assert_eq!(strategy.delay(0), Duration::from_millis(100));
        assert_eq!(strategy.delay(5), Duration::from_millis(100));
    }

    #[test]
    fn test_retry_strategy_exponential() {
        let strategy = RetryStrategy::ExponentialBackoff {
            initial: Duration::from_millis(100),
            max: Duration::from_secs(10),
            multiplier: 2.0,
            jitter: 0.0, // No jitter for predictable tests
        };
        
        assert_eq!(strategy.delay(0), Duration::from_millis(100));
        assert_eq!(strategy.delay(1), Duration::from_millis(200));
        assert_eq!(strategy.delay(2), Duration::from_millis(400));
    }

    #[test]
    fn test_retry_strategy_linear() {
        let strategy = RetryStrategy::Linear {
            initial: Duration::from_millis(100),
            increment: Duration::from_millis(50),
            max: Duration::from_secs(5),
        };
        
        assert_eq!(strategy.delay(0), Duration::from_millis(100));
        assert_eq!(strategy.delay(1), Duration::from_millis(150));
        assert_eq!(strategy.delay(2), Duration::from_millis(200));
    }

    #[test]
    fn test_circuit_breaker_closed_to_open() {
        let mut cb = CircuitBreaker::new(3, Duration::from_secs(10));
        
        assert_eq!(cb.state(), &CircuitState::Closed);
        assert!(cb.can_execute());
        
        // Record failures
        cb.record_failure();
        assert_eq!(cb.failure_count(), 1);
        assert_eq!(cb.state(), &CircuitState::Closed);
        
        cb.record_failure();
        assert_eq!(cb.failure_count(), 2);
        assert_eq!(cb.state(), &CircuitState::Closed);
        
        cb.record_failure();
        assert_eq!(cb.failure_count(), 3);
        assert!(matches!(cb.state(), CircuitState::Open { .. }));
        assert!(!cb.can_execute());
    }

    #[test]
    fn test_circuit_breaker_reset_on_success() {
        let mut cb = CircuitBreaker::new(3, Duration::from_secs(10));
        
        cb.record_failure();
        cb.record_failure();
        assert_eq!(cb.failure_count(), 2);
        
        cb.record_success();
        assert_eq!(cb.failure_count(), 0);
        assert_eq!(cb.state(), &CircuitState::Closed);
    }

    #[tokio::test]
    async fn test_retry_executor_success() {
        let config = RecoveryConfig {
            max_retries: 3,
            initial_delay: Duration::from_millis(10),
            ..Default::default()
        };
        
        let mut executor = RetryExecutor::new(config);
        
        let result = executor.execute(|| async { Ok::<i32, std::io::Error>(42) }).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), 42);
    }

    #[tokio::test]
    async fn test_retry_executor_eventual_success() {
        let config = RecoveryConfig {
            max_retries: 3,
            initial_delay: Duration::from_millis(10),
            ..Default::default()
        };
        
        let mut executor = RetryExecutor::new(config);
        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        
        let result = {
            let attempts = attempts.clone();
            executor.execute(move || {
                let current_attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                async move {
                    if current_attempt < 3 {
                        Err(std::io::Error::new(std::io::ErrorKind::Other, "temp failure"))
                    } else {
                        Ok(42)
                    }
                }
            }).await
        };
        
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), 42);
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn test_retry_executor_max_retries_exceeded() {
        let config = RecoveryConfig {
            max_retries: 2,
            initial_delay: Duration::from_millis(10),
            ..Default::default()
        };
        
        let mut executor = RetryExecutor::new(config);
        
        let result = executor.execute(|| async {
            Err::<i32, _>(std::io::Error::new(std::io::ErrorKind::Other, "persistent failure"))
        }).await;
        
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), RecoveryError::MaxRetriesExceeded { attempts: 3, .. }));
    }

    #[tokio::test]
    async fn test_retry_executor_with_timeout() {
        let config = RecoveryConfig {
            max_retries: 1,
            initial_delay: Duration::from_millis(10),
            ..Default::default()
        };
        
        let mut executor = RetryExecutor::new(config);
        
        let result = executor.execute_with_timeout(
            || async {
                sleep(Duration::from_millis(100)).await;
                Ok::<i32, std::io::Error>(42)
            },
            Duration::from_millis(50)
        ).await;
        
        assert!(result.is_err());
        assert!(matches!(result.unwrap_err(), RecoveryError::OperationTimeout { .. }));
    }
}