// ABOUTME: Nomi.ai API integration module for message fetching and authentication
// ABOUTME: Contains HTTP client, message models, and API response handling

pub mod models;
pub mod client;
pub mod api;

pub use models::{Message, EncryptedMessage, NomiError};
pub use client::{HttpClient, HttpResponse};
pub use api::{NomiClient, MessageFetchParams};