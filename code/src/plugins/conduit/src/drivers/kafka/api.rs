//! The requests this driver sends, each with its response type and the
//! versions it knows how to fill in.

use kafka_protocol::{
    messages::{
        ApiKey, ApiVersionsRequest, ApiVersionsResponse, ConsumerGroupDescribeRequest, ConsumerGroupDescribeResponse,
        CreateTopicsRequest, CreateTopicsResponse, DeleteGroupsRequest, DeleteGroupsResponse, DeleteTopicsRequest,
        DeleteTopicsResponse, DescribeConfigsRequest, DescribeConfigsResponse, DescribeGroupsRequest,
        DescribeGroupsResponse, FetchRequest, FetchResponse, FindCoordinatorRequest, FindCoordinatorResponse,
        ListGroupsRequest, ListGroupsResponse, ListOffsetsRequest, ListOffsetsResponse, MetadataRequest,
        MetadataResponse, OffsetCommitRequest, OffsetCommitResponse, OffsetFetchRequest, OffsetFetchResponse,
        ProduceRequest, ProduceResponse, SaslAuthenticateRequest, SaslAuthenticateResponse, SaslHandshakeRequest,
        SaslHandshakeResponse,
    },
    protocol::{Decodable, Encodable, HeaderVersion},
};

/// A request the driver sends.
///
/// `MIN..=MAX` are the versions whose fields the driver fills in: below
/// `MIN` a field it needs is missing; above `MAX` the request names topics
/// by id instead of by name, or batches several groups (shapes the driver
/// doesn't build). The version used is the highest both sides support.
pub(crate) trait Api: Encodable + HeaderVersion {
    const KEY: ApiKey;
    const MIN: i16;
    const MAX: i16;
    type Response: Decodable + HeaderVersion;
}

macro_rules! api {
    ($($req:ty => $resp:ty, $key:ident, $min:literal..=$max:literal;)*) => {$(
        impl Api for $req {
            const KEY: ApiKey = ApiKey::$key;
            const MIN: i16 = $min;
            const MAX: i16 = $max;
            type Response = $resp;
        }
    )*};
}

api! {
    ApiVersionsRequest => ApiVersionsResponse, ApiVersions, 0..=3;
    SaslHandshakeRequest => SaslHandshakeResponse, SaslHandshake, 1..=1;
    SaslAuthenticateRequest => SaslAuthenticateResponse, SaslAuthenticate, 0..=2;
    // v1: controller id and internal flags.
    MetadataRequest => MetadataResponse, Metadata, 1..=12;
    // v1: one timestamp per partition.
    ListOffsetsRequest => ListOffsetsResponse, ListOffsets, 1..=8;
    // v13+ name topics by id.
    FetchRequest => FetchResponse, Fetch, 4..=12;
    ProduceRequest => ProduceResponse, Produce, 3..=11;
    CreateTopicsRequest => CreateTopicsResponse, CreateTopics, 2..=7;
    // v6 names topics in another field.
    DeleteTopicsRequest => DeleteTopicsResponse, DeleteTopics, 1..=5;
    DescribeConfigsRequest => DescribeConfigsResponse, DescribeConfigs, 1..=4;
    // v5: the group type (classic or the KIP-848 consumer protocol).
    ListGroupsRequest => ListGroupsResponse, ListGroups, 0..=5;
    DescribeGroupsRequest => DescribeGroupsResponse, DescribeGroups, 0..=5;
    // v4+ batch keys.
    FindCoordinatorRequest => FindCoordinatorResponse, FindCoordinator, 0..=3;
    // v2: every topic of the group (null topics); v8+ batch groups.
    OffsetFetchRequest => OffsetFetchResponse, OffsetFetch, 2..=7;
    OffsetCommitRequest => OffsetCommitResponse, OffsetCommit, 2..=8;
    DeleteGroupsRequest => DeleteGroupsResponse, DeleteGroups, 0..=2;
    // Groups on the KIP-848 consumer protocol (Kafka 4).
    ConsumerGroupDescribeRequest => ConsumerGroupDescribeResponse, ConsumerGroupDescribe, 0..=1;
}

/// The highest version both the driver (`ours`) and the broker (`theirs`)
/// support, if any.
pub(crate) fn negotiate(ours: (i16, i16), theirs: (i16, i16)) -> Option<i16> {
    let v = ours.1.min(theirs.1);
    (v >= ours.0.max(theirs.0)).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiates_the_highest_common_version() {
        assert_eq!(negotiate((1, 12), (0, 13)), Some(12));
        assert_eq!(negotiate((1, 12), (0, 9)), Some(9));
        assert_eq!(negotiate((4, 12), (0, 3)), None);
        assert_eq!(negotiate((0, 3), (4, 9)), None);
    }
}
