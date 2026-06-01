use std::{collections::HashMap, env, error::Error, iter, sync::Arc};

use dotenv::dotenv;
use ollama_rs::{
    IntoUrl, Ollama,
    generation::chat::{ChatMessage, request::ChatMessageRequest},
};
use serenity::{
    all::{ChannelId, GetMessages, Message},
    async_trait,
    prelude::*,
};
use tiny_bail::prelude::*;

struct Handler {
    ollama: Arc<Ollama>,
    model: String,
    prompt: String,
    channel: Option<ChannelId>,
    limit: u8,
    reset: String,
    locks: Mutex<HashMap<ChannelId, Arc<()>>>,
}

impl Handler {
    fn new(
        host: impl IntoUrl,
        port: u16,
        model: String,
        prompt: String,
        channel: Option<ChannelId>,
        limit: u8,
        reset: String,
    ) -> Self {
        Self {
            ollama: Arc::new(Ollama::new(host, port)),
            model,
            prompt,
            channel,
            limit,
            reset,
            locks: Mutex::new(HashMap::new()),
        }
    }
}

#[async_trait]
impl EventHandler for Handler {
    async fn message(&self, ctx: Context, msg: Message) {
        let current_user = r!(ctx.cache()).current_user().clone();
        if msg.author.bot {
            return;
        }

        if !msg.mentions_user_id(current_user.id)
            && !msg
                .content
                .to_lowercase()
                .contains(&current_user.display_name().to_lowercase())
            && Some(msg.channel_id) != self.channel
        {
            return;
        }

        let mut history = r!(msg
            .channel_id
            .messages(&ctx.http, GetMessages::new().limit(self.limit))
            .await);
        if let Some(pos) = history.iter().position(|m| m.content.trim() == self.reset) {
            history.truncate(pos);
        };

        if history.len() == 0 {
            return;
        }

        let mut lock = {
            let mut locks = self.locks.lock().await;
            let lock = Arc::new(());
            locks.insert(msg.channel_id, lock.clone());
            lock
        };

        let typing = msg.channel_id.start_typing(&ctx.http);
        let messages: Vec<ChatMessage> = iter::once(ChatMessage::system(
            self.prompt.replace("{name}", &current_user.display_name()),
        ))
        .chain(history.into_iter().rev().map(|m| {
            if m.author.id == current_user.id {
                ChatMessage::assistant(m.content)
            } else {
                ChatMessage::user(format!("{}: {}", m.author.display_name(), m.content))
            }
        }))
        .collect();

        println!("--------------------");
        for m in &messages {
            println!("{:?}: {}", m.role, m.content);
        }

        let res = r!(self
            .ollama
            .send_chat_messages(ChatMessageRequest::new(self.model.clone(), messages))
            .await);

        if Arc::get_mut(&mut lock).is_some() {
            return;
        }

        typing.stop();
        let response = if res
            .message
            .content
            .to_lowercase()
            .starts_with(&current_user.display_name().to_lowercase())
        {
            res.message.content[current_user.display_name().len() + 2..]
                .trim_start()
                .to_string()
        } else {
            res.message.content
        };

        let response = response.lines().next().unwrap_or("").to_string();
        println!("{}", response);
        r!(msg.channel_id.say(&ctx, &response).await);
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    dotenv().ok();
    env_logger::init();

    let token = env::var("DISCORD_TOKEN")?;
    let channel = env::var("DISCORD_CHANNEL")
        .ok()
        .map(|c| c.parse().ok())
        .flatten();
    let host = env::var("OLLAMA_HOST")?;
    let port = env::var("OLLAMA_PORT")?.parse()?;
    let model = env::var("OLLAMA_MODEL")?;
    let limit = env::var("MESSAGE_LIMIT")?.parse()?;
    let reset = env::var("MESSAGE_RESET")?;

    let mut prompt = String::new();
    let mut prompt_i = 0;
    loop {
        let var_name = format!("PROMPT_{}", prompt_i);
        match env::var(&var_name) {
            Ok(value) => {
                if !prompt.is_empty() {
                    prompt.push(' ');
                }
                prompt.push_str(&value);
                prompt_i += 1;
            }
            Err(_) => break,
        }
    }

    let intents = GatewayIntents::GUILD_MESSAGES
        | GatewayIntents::DIRECT_MESSAGES
        | GatewayIntents::MESSAGE_CONTENT;
    let mut client = Client::builder(&token, intents)
        .event_handler(Handler::new(
            host,
            port,
            model,
            prompt,
            channel.map(ChannelId::new),
            limit,
            reset,
        ))
        .await?;
    client.start().await?;
    Ok(())
}
