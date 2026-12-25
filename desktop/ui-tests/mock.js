// A fake Tauri back end for the UI tests (see run.mjs). It answers the
// commands the page calls with fixed data; `window.__calls` records them.
(() => {
  const calls = [];
  window.__calls = calls;
  const A = "PIP-AAAA-BBBB", B = "PIP-CCCC-DDDD";
  const now = Math.floor(Date.now() / 1000);
  const DAY = 86400;
  const img = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";
  // A short silent WAV file.
  const wav = "UklGRiQAAABXQVZFZm10IBAAAAABAAEAQB8AAIA+AAACABAAZGF0YQAAAAA=";
  const att = (id, extra) => ({ Attachment: Object.assign({ attachment_id: id, mime: "image/jpeg", name: "photo.jpg", size: 100, caption: "", thumbnail: null, complete: true, view_once: false, opened: false }, extra) });
  const msg = (id, from, sent_at, content, status) => ({ id, conversation: { Direct: A }, from, sent_at, received_at: sent_at, content, status: status || "Received" });
  const msgs = [
    msg("0", A, now - 10 * DAY, { Text: "Eski mesaj" }),
    msg("1", A, now - DAY, { Text: "Dünden" }),
    msg("2", A, now, { Text: "Selam" }),
    msg("3", A, now, att("aa", { view_once: true })),
    msg("4", null, now, att("bb", { mime: "audio/wav", name: "ses.wav", size: 32044 * 7 }), "Delivered"),
    msg("5", null, now, att("cc", { view_once: true, opened: true }), "Delivered"),
  ];
  const convs = [
    { conversation: { Direct: A }, title: "Ayşe", last: msgs[2], timer: 0, archived: false, muted: true, unread: 3 },
    { conversation: { Direct: B }, title: "Mehmet", last: null, timer: 0, archived: true, muted: false, unread: 0 },
  ];
  const cfg = { lan: true, tor: true, auto_lock_mins: 5, wipe_after: 0, theme: "dark", lang: "tr", notify: "generic", voice_mask: true };
  const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
  const handlers = {
    status: () => ({ has_account: true, unlocked: true, token: "PIP-ME", presence: "online", net: { lan_peers: 1, tor_peers: 0, tor: "ready", tor_detail: "", onion: null, seq: 1 }, config: cfg, screen_locked: false, wait_secs: 0, version: "0.7.1" }),
    contacts: () => [
      { token: A, nickname: "Ayşe", status: "Accepted", card: "", presence: "online", verified: true },
      { token: B, nickname: "Mehmet", status: "Accepted", card: "", presence: "offline", verified: false },
    ].concat(window.__request ? [{ token: "PIP-RRRR-SSSS", nickname: "", status: "Request", card: "", presence: null, verified: false }] : []),
    contact_action: (a) => {
      if (a.action === "remove" && a.tokenStr === "PIP-RRRR-SSSS") window.__request = false;
      return null;
    },
    groups: () => (window.__joined ? [{ id: "ab12", name: "Kamp", admin: "PIP-EEEE-FFFF", members: ["PIP-EEEE-FFFF", "PIP-ME"], i_am_admin: false }] : []),
    group_invites: () => (window.__invite && !window.__joined ? [{ group_id: "ab12", name: "Kamp", from: "PIP-EEEE-FFFF", members: 2, at: now }] : []),
    answer_group_invite: (a) => {
      if (a.accept) window.__joined = true;
      else window.__invite = false;
      return null;
    },
    conversations: () => convs,
    messages: () => msgs,
    support_email: () => "destek@example.org",
    receipts_enabled: () => true,
    take_pending_card: () => null,
    open_view_once: () => img,
    attachment_data: () => wav,
    send_text: (a) => msg("n" + calls.length, null, Math.floor(Date.now() / 1000), { Text: a.text }, "Sent"),
    conversation_action: (a) => {
      const c = convs.find((x) => same(x.conversation, a.conversation));
      if (a.action === "archive") c.archived = true;
      if (a.action === "unarchive") c.archived = false;
      if (a.action === "read") c.unread = 0;
      return null;
    },
    // "pw" is the account password, "panic" the panic password.
    unlock_archive: (a) => {
      if (a.passphrase === "panic") for (const c of convs) c.archived = false;
      else if (a.passphrase !== "pw") throw "Parola yanlış.";
      return null;
    },
    profile: () => ({ token: "PIP-ME", card: "pippop2.x", qr_svg: "<svg></svg>", onion: null }),
    "plugin:barcode-scanner|check_permissions": () => ({ camera: "granted" }),
    // The scan only ends when it is cancelled.
    "plugin:barcode-scanner|scan": () => new Promise((_, reject) => { window.__cancelScan = () => reject(new Error("cancelled")); }),
    "plugin:barcode-scanner|cancel": () => { if (window.__cancelScan) window.__cancelScan(); return null; },
  };
  window.__TAURI__ = {
    core: { invoke: async (cmd, args) => { calls.push([cmd, args]); const h = handlers[cmd]; return h ? h(args || {}) : null; } },
    event: { listen: async () => () => {} },
    dialog: { ask: async () => true },
  };
})();
