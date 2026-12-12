#![cfg(feature = "redis-storage")]

use telers::throttling::{RedisStorage, Storage, Strategy};

use futures_util::future::join_all;
use std::{env, process, time::Duration};
use tokio::time::sleep;

fn storage(prefix: &str) -> RedisStorage {
    RedisStorage::new(env::var("REDIS_URL").unwrap())
        .unwrap()
        .with_prefix(format!("telers-test-{prefix}:{}", process::id()))
}

#[tokio::test]
#[ignore = "requires Redis at REDIS_URL"]
async fn concurrent_replicas_allow_one_request_and_share_the_count() {
    let replicas = [storage("shared"), storage("shared")];
    let key = Strategy::UserInChat.apply(10, 20, None, None);
    let rate = Duration::from_secs(5);
    let requests = (0..16).map(|i| replicas[i % 2].check(1, key.clone(), rate));
    let mut counts = Vec::new();
    for result in join_all(requests).await {
        if let Some(info) = result.unwrap() {
            assert!(info.time_left <= rate);
            counts.push(info.exceeded_count);
        }
    }
    counts.sort_unstable();
    assert_eq!(counts, (1..16).collect::<Vec<_>>());

    let restarted = storage("shared");
    let info = restarted
        .check(1, key.clone(), Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(info.exceeded_count, 16);
    assert!(info.time_left <= rate);
    assert_eq!(restarted.check(2, key.clone(), rate).await.unwrap(), None);
    assert_eq!(storage("other").check(1, key, rate).await.unwrap(), None);
}

#[tokio::test]
#[ignore = "requires Redis at REDIS_URL"]
async fn redis_allows_another_request_after_expiry() {
    let storage = storage("expiry");
    let key = Strategy::UserInChat.apply(10, 20, None, None);
    let rate = Duration::from_micros(500);

    assert_eq!(storage.check(1, key.clone(), rate).await.unwrap(), None);
    sleep(Duration::from_millis(20)).await;
    assert_eq!(storage.check(1, key, rate).await.unwrap(), None);
}
