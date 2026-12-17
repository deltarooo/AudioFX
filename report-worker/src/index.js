// Takes problem reports from AudioFX and sends them as Discord DMs from a bot. The bot token
// stays here as a secret, the app only knows this Worker's address. The bot has to share a
// server with the person it DMs.

const DISCORD_API = "https://discord.com/api/v10";

const MAX_BODY = 600_000;
const MAX_TITLE = 100;
const MAX_TEXT = 4000;
// Discord cuts a message at 2000 characters, the rest goes in the attached files
const MAX_MESSAGE = 1900;

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (request.method !== "POST" || url.pathname !== "/report") {
      return new Response("Not found", { status: 404 });
    }
    const address = request.headers.get("CF-Connecting-IP") || "unknown";
    const { success } = await env.LIMITER.limit({ key: address });
    if (!success) {
      return new Response("Too many reports, try again in a minute", { status: 429 });
    }
    const body = await request.text();
    if (body.length > MAX_BODY) {
      return new Response("Report too large", { status: 413 });
    }
    let report;
    try {
      report = JSON.parse(body);
    } catch {
      return new Response("Not JSON", { status: 400 });
    }
    const field = (name, max) => String(report[name] ?? "").slice(0, max);
    const title = field("title", MAX_TITLE).trim();
    if (!title) {
      return new Response("Missing title", { status: 400 });
    }

    const header = `**${title}**\nAudioFX ${field("version", 20)}, ${field("system", 120)}`;
    const text = field("text", MAX_TEXT);
    const message = `${header}\n\n${text}`.slice(0, MAX_MESSAGE);
    const form = new FormData();
    // nobody can ping @everyone through a report
    form.append("payload_json", JSON.stringify({ content: message, allowed_mentions: { parse: [] } }));
    // one file with everything, easier to read through or hand to someone
    const file = [
      title,
      `AudioFX ${field("version", 20)}, ${field("system", 120)}`,
      "",
      text,
      "",
      "== Settings ==",
      field("settings", MAX_BODY),
      "",
      "== Log ==",
      field("log", MAX_BODY),
    ].join("\n");
    form.append("files[0]", new Blob([file], { type: "text/plain" }), "report.txt");

    const channel = await dmChannel(env);
    const sent = channel && (await discord(env, `/channels/${channel}/messages`, { method: "POST", body: form }));
    if (!sent || !sent.ok) {
      return new Response("Couldn't post the report", { status: 502 });
    }
    return new Response("ok");
  },
};

function discord(env, path, init) {
  return fetch(DISCORD_API + path, { ...init, headers: { ...init.headers, Authorization: `Bot ${env.DISCORD_TOKEN}` } });
}

// Discord hands back the same DM channel every time, so there is nothing to keep
async function dmChannel(env) {
  const response = await discord(env, "/users/@me/channels", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ recipient_id: env.OWNER_ID }),
  });
  return response.ok ? (await response.json()).id : null;
}
