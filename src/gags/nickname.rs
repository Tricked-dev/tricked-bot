//! Renames the author after a random cached member of the guild.

use anyhow::Result;
use rand::seq::IteratorRandom;
use twilight_model::{
    channel::Message,
    id::{Id, marker::GuildMarker},
};

use crate::bot::Bot;

/// Gives the author someone else's name.
pub async fn steal(bot: &Bot, msg: &Message) -> Result<()> {
    let Some(guild) = msg.guild_id else { return Ok(()) };
    if let Some(name) = random_member_name(bot, guild) {
        bot.http.update_guild_member(guild, msg.author.id).nick(Some(&name)).await?;
    }
    Ok(())
}

/// The nickname, or else the username, of a random cached member. The cache guards drop before the caller awaits.
fn random_member_name(bot: &Bot, guild: Id<GuildMarker>) -> Option<String> {
    let &victim = bot.cache.guild_members(guild)?.iter().choose(&mut rand::rng())?;
    let nick = bot.cache.member(guild, victim).and_then(|member| member.nick().map(str::to_owned));
    nick.or_else(|| bot.cache.user(victim).map(|user| user.name.clone()))
}
