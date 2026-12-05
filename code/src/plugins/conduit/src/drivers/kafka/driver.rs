//! The [`Driver`] for a Kafka cluster: commands dispatched to their modules.

use std::sync::atomic::AtomicU32;

use crate::core::{Completion, Driver, Exec, Node, Output, Result, async_trait};

use crate::drivers::kafka::{
    admin, client::Client, command::Command, complete, config::Config, consume, info, produce, time, tree,
};

/// A connection to a Kafka (or Redpanda) cluster.
pub struct Kafka {
    client: Client,
    /// The next partition for an unkeyed `produce` without `--partition`.
    round_robin: AtomicU32,
}

impl Kafka {
    /// Connect to the first bootstrap broker of `cfg` that answers.
    pub async fn connect(cfg: &Config) -> Result<Self> {
        Ok(Self { client: Client::connect(cfg).await?, round_robin: AtomicU32::new(0) })
    }
}

#[async_trait]
impl Driver for Kafka {
    async fn execute(&self, statement: &str, exec: &Exec) -> Result<()> {
        let client = &self.client;
        let out = match Command::parse(statement, time::now_ms())? {
            Command::Help => Output::text(info::HELP),
            Command::Topics => admin::topics(client).await?,
            Command::Describe(topic) => admin::describe(client, &topic).await?,
            Command::Config(target) => admin::config(client, &target).await?,
            Command::Brokers => admin::brokers(client).await?,
            Command::Groups => {
                for out in admin::groups(client).await? {
                    if !exec.sink.emit(out) {
                        break;
                    }
                }
                return Ok(());
            },
            Command::Group(id) => admin::group(client, &id).await?,
            Command::Consume(c) => return consume::consume(client, &c, exec).await,
            Command::Produce(p) => produce::produce(client, &p, &self.round_robin).await?,
            Command::CreateTopic(c) => admin::create_topic(client, &c).await?,
            Command::DeleteTopic(name) => admin::delete_topic(client, &name).await?,
            Command::DeleteGroup(id) => admin::delete_group(client, &id).await?,
            Command::Commit(c) => admin::commit(client, &c).await?,
        };
        exec.sink.emit(out);
        Ok(())
    }

    async fn children(&self, path: &[String]) -> Result<Vec<Node>> {
        tree::children(&self.client, path).await
    }

    async fn completions(&self) -> Result<Vec<Completion>> {
        complete::completions(&self.client).await
    }

    async fn close(&self) -> Result<()> {
        self.client.close();
        Ok(())
    }
}
