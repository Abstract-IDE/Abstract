//! `produce`: one message to a partition's leader, acknowledged by every
//! in-sync replica.

use std::{
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};

use crate::core::{Error, Output, Result};
use bytes::{Bytes, BytesMut};
use kafka_protocol::{
    indexmap::IndexMap,
    messages::{
        ProduceRequest,
        produce_request::{PartitionProduceData, TopicProduceData},
    },
    protocol::StrBytes,
    records::{
        Compression, NO_PARTITION_LEADER_EPOCH, NO_PRODUCER_EPOCH, NO_PRODUCER_ID, NO_SEQUENCE, Record,
        RecordBatchEncoder, RecordEncodeOptions, TimestampType,
    },
};

use crate::drivers::kafka::{
    client::{Client, no_partition, topic_name},
    codes,
    command::Produce,
    partitioner, time,
};

/// How often a produce is retried while the partition's leader moves.
const LEADER_RETRIES: u32 = 15;

/// Write `p`; the status names the partition and offset it got.
pub(crate) async fn produce(client: &Client, p: &Produce, round_robin: &AtomicU32) -> Result<Output> {
    let mut retries = 0;
    loop {
        let topology = client.topology(Some(std::slice::from_ref(&p.topic))).await?;
        let topic = topology.topic(&p.topic)?;
        let count = i32::try_from(topic.partitions.len()).unwrap_or(i32::MAX);
        if count == 0 {
            return Err(Error::query(format!("topic {:?} has no partitions", p.topic)));
        }
        let partition = match (p.partition, &p.key) {
            (Some(n), _) => n,
            (None, Some(key)) => partitioner::partition_for(key.as_bytes(), count),
            (None, None) => {
                i32::try_from(round_robin.fetch_add(1, Ordering::Relaxed) % count.unsigned_abs()).unwrap_or(0)
            },
        };
        let leader = topic.partitions.get(&partition).ok_or_else(|| no_partition(&p.topic, partition))?.leader;

        let timeout_ms = p.timeout.map_or(client.timeout_ms(), |t| i32::try_from(t.as_millis()).unwrap_or(i32::MAX));
        let req = ProduceRequest::default().with_acks(-1).with_timeout_ms(timeout_ms).with_topic_data(vec![
            TopicProduceData::default().with_name(topic_name(&p.topic)).with_partition_data(vec![
                PartitionProduceData::default().with_index(partition).with_records(Some(encode(p)?)),
            ]),
        ]);
        let conn = client.broker(leader).await?;
        let resp = conn.send(&req).await?;
        let part = resp
            .responses
            .iter()
            .flat_map(|t| &t.partition_responses)
            .find(|r| r.index == partition)
            .ok_or_else(|| Error::query("the broker's answer doesn't mention the partition"))?;
        // A new topic's leaders may still be settling.
        if codes::leader_moved(part.error_code) && retries < LEADER_RETRIES {
            retries += 1;
            tokio::time::sleep(Duration::from_millis(200)).await;
            continue;
        }
        codes::check(
            part.error_code,
            part.error_message.as_ref(),
            format!("topic {:?} partition {partition}", p.topic),
        )?;
        return Ok(Output::status(format!(
            "produced to {} partition {partition} at offset {}",
            p.topic, part.base_offset
        )));
    }
}

/// The message as a one-record batch (magic 2, uncompressed).
fn encode(p: &Produce) -> Result<Bytes> {
    let headers: IndexMap<StrBytes, Option<Bytes>> = p
        .headers
        .iter()
        .map(|(k, v)| (StrBytes::from_string(k.clone()), Some(Bytes::from(v.clone().into_bytes()))))
        .collect();
    let record = Record {
        transactional: false,
        control: false,
        delete_horizon: false,
        partition_leader_epoch: NO_PARTITION_LEADER_EPOCH,
        producer_id: NO_PRODUCER_ID,
        producer_epoch: NO_PRODUCER_EPOCH,
        timestamp_type: TimestampType::Creation,
        offset: 0,
        sequence: NO_SEQUENCE,
        timestamp: time::now_ms(),
        key: p.key.as_ref().map(|k| Bytes::from(k.clone().into_bytes())),
        value: Some(Bytes::from(p.payload.clone().into_bytes())),
        headers,
    };
    let mut buf = BytesMut::new();
    let options = RecordEncodeOptions { version: 2, compression: Compression::None };
    RecordBatchEncoder::encode(&mut buf, [&record], &options)
        .map_err(|e| Error::other(format!("encoding the message: {e}")))?;
    Ok(buf.freeze())
}
