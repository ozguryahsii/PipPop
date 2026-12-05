// PipPop – Secure Messenger UI.
// Security rule: text that came from other people is only ever written with
// textContent, never as HTML.
"use strict";

const T = window.__TAURI__;
const invoke = (cmd, args) => T.core.invoke(cmd, args);
const $ = (id) => document.getElementById(id);

const state = {
  current: null, // Conversation, e.g. {Direct:"PIP-…"} or {Group:"ab12…"}
  contacts: [],
  groups: [],
  convs: [],
  progress: {}, // message id -> "3/10"
  imageCache: {}, // attachment id -> data URL
};

const key = (c) => JSON.stringify(c);
const same = (a, b) => a && b && key(a) === key(b);

function el(tag, opts = {}, ...children) {
  const e = document.createElement(tag);
  if (opts.cls) e.className = opts.cls;
  if (opts.text !== undefined) e.textContent = opts.text;
  if (opts.title) e.title = opts.title;
  if (opts.onclick) e.addEventListener("click", opts.onclick);
  for (const c of children) if (c) e.append(c);
  return e;
}

function toast(text) {
  const t = $("toast");
  t.textContent = text;
  t.classList.remove("hidden");
  clearTimeout(toast.timer);
  toast.timer = setTimeout(() => t.classList.add("hidden"), 3000);
}

async function call(cmd, args) {
  try {
    return await invoke(cmd, args);
  } catch (e) {
    toast(String(e));
    throw e;
  }
}

const TIMER_LABELS = {
  0: "kapalı", 30: "30 saniye", 300: "5 dakika", 3600: "1 saat", 28800: "8 saat",
  86400: "1 gün", 604800: "1 hafta", 2419200: "4 hafta",
};
const timerLabel = (s) => TIMER_LABELS[s] || `${s} saniye`;

function fmtTime(secs) {
  const d = new Date(secs * 1000);
  const now = new Date();
  const hm = d.toLocaleTimeString("tr-TR", { hour: "2-digit", minute: "2-digit" });
  return d.toDateString() === now.toDateString() ? hm : `${d.toLocaleDateString("tr-TR")} ${hm}`;
}

function fmtSize(n) {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(0)} KB`;
  return `${(n / 1024 / 1024).toFixed(1)} MB`;
}

function bytesToDataUrl(bytes, mime) {
  let bin = "";
  const arr = new Uint8Array(bytes);
  for (let i = 0; i < arr.length; i++) bin += String.fromCharCode(arr[i]);
  return `data:${mime};base64,${btoa(bin)}`;
}

function contactName(token) {
  const c = state.contacts.find((x) => x.token === token);
  return c && c.nickname ? c.nickname : token;
}

// ─────────────────────────────── lock screen ───────────────────────────────

// Removes every message and name from the window (lock).
function clearSensitive() {
  closeModal();
  state.current = null;
  state.contacts = state.groups = state.convs = [];
  state.imageCache = {};
  $("messages").replaceChildren();
  $("conv-list").replaceChildren();
  $("requests").replaceChildren();
  $("chat-view").classList.add("hidden");
  $("empty").classList.remove("hidden");
}

async function showLock(keepError) {
  const st = await invoke("status");
  if (st.unlocked) return showMain();
  clearSensitive();
  document.body.classList.remove("blurred");
  $("main").classList.add("hidden");
  $("lock").classList.remove("hidden");
  $("create-form").classList.toggle("hidden", st.has_account);
  $("unlock-form").classList.toggle("hidden", !st.has_account);
  $("restore-links").classList.toggle("hidden", st.has_account);
  $("screen-lock-note").classList.toggle("hidden", !st.screen_locked);
  if (!keepError) $("lock-error").textContent = "";
  lockCountdown(st.wait_secs);
  (st.has_account ? $("unlock-pass") : $("create-pass")).focus();
}

// After too many wrong passwords the button waits; this shows how long.
function lockCountdown(secs) {
  clearInterval(lockCountdown.timer);
  const btn = $("unlock-btn");
  const until = Date.now() + secs * 1000;
  const tick = () => {
    const left = Math.ceil((until - Date.now()) / 1000);
    if (left <= 0) {
      clearInterval(lockCountdown.timer);
      btn.disabled = false;
      btn.textContent = "Kilidi aç";
      return;
    }
    btn.disabled = true;
    const h = Math.floor(left / 3600), m = Math.floor((left % 3600) / 60), sec = left % 60;
    btn.textContent = `Bekle: ${h ? h + " sa " : ""}${m} dk ${String(sec).padStart(2, "0")} sn`;
  };
  tick();
  if (secs > 0) lockCountdown.timer = setInterval(tick, 1000);
}

// Strength bar under a new-password field.
function meter(input) {
  const fill = el("span");
  const hint = el("span", { cls: "hint" });
  const box = el("div", { cls: "meter" }, el("div", { cls: "bar" }, fill), hint);
  let seq = 0;
  input.addEventListener("input", async () => {
    const mine = ++seq;
    if (!input.value) {
      fill.style.width = "0";
      hint.textContent = "";
      return;
    }
    const r = await invoke("password_strength", { password: input.value });
    if (mine !== seq) return;
    fill.className = `s${r.score}`;
    fill.style.width = `${(r.score + 1) * 20}%`;
    const label = r.ok ? "Güçlü" : r.score >= 2 ? "Orta" : "Zayıf";
    hint.textContent = `${label}. ${r.ok ? "" : r.hint}`;
  });
  return box;
}

async function withBusy(fn) {
  $("lock-busy").classList.remove("hidden");
  $("lock-error").textContent = "";
  try {
    await fn();
    await showMain();
  } catch (e) {
    // The account may be gone (wipe after too many wrong passwords), or a
    // wait may have started: show the screen as it is now.
    await showLock(true);
    $("lock-error").textContent = String(e);
  } finally {
    $("lock-busy").classList.add("hidden");
  }
}

$("create-form").addEventListener("submit", (ev) => {
  ev.preventDefault();
  const p1 = $("create-pass").value;
  if (p1 !== $("create-pass2").value) {
    $("lock-error").textContent = "Parolalar aynı değil.";
    return;
  }
  withBusy(async () => {
    await invoke("create_account", { passphrase: p1 });
    // Show the recovery words once, right away.
    setTimeout(() => showWords(p1), 300);
  });
});

function passInput(placeholder, auto = "new-password") {
  const i = el("input");
  i.type = "password";
  i.placeholder = placeholder;
  i.autocomplete = auto;
  return i;
}

// Shared by both restore paths: the new password for this device.
function newPassFields() {
  const p1 = passInput("Bu cihaz için yeni parola (en az 12 karakter)");
  const p2 = passInput("Yeni parolayı tekrar yaz");
  return { p1, p2, meter: meter(p1), ok: () => p1.value === p2.value };
}
$("create-meter").replaceWith(meter($("create-pass")));

$("restore-backup-btn").addEventListener("click", () => {
  let path = null;
  const fileLabel = el("span", { cls: "hint", text: "Dosya seçilmedi" });
  const pick = el("button", { text: "Yedek dosyasını seç", onclick: async () => {
    path = await T.dialog.open({ multiple: false, directory: false, filters: [{ name: "PipPop yedeği", extensions: ["pipbackup"] }] });
    fileLabel.textContent = path || "Dosya seçilmedi";
  } });
  const bpw = passInput("Yedek parolası", "off");
  const np = newPassFields();
  const err = el("p", { cls: "error" });
  const go = el("button", { cls: "primary", text: "Geri yükle", onclick: async () => {
    if (!path) return (err.textContent = "Önce yedek dosyasını seç.");
    if (!np.ok()) return (err.textContent = "Parolalar aynı değil.");
    go.disabled = true;
    err.textContent = "";
    try {
      await invoke("restore_backup", { path, backupPassword: bpw.value, passphrase: np.p1.value });
      closeModal();
      await showMain();
      toast("Yedek geri yüklendi. Şifreli oturumlar kişilerin bağlanınca kendiliğinden yenilenir.");
    } catch (e) {
      err.textContent = String(e);
    } finally {
      go.disabled = false;
    }
  } });
  showModal("Yedekten geri yükle",
    el("p", { cls: "hint", text: "Kişilerin, grupların ve mesajların geri gelir. Token'ın ve Tor adresin aynı kalır." }),
    el("div", { cls: "row" }, pick, fileLabel), bpw, np.p1, np.meter, np.p2, err, go);
});

$("restore-words-btn").addEventListener("click", () => {
  const words = el("textarea");
  words.rows = 4;
  words.placeholder = "24 kurtarma kelimesini sırasıyla, aralarında boşluk bırakarak yaz";
  words.autocomplete = "off";
  words.spellcheck = false;
  const np = newPassFields();
  const err = el("p", { cls: "error" });
  const go = el("button", { cls: "primary", text: "Hesabımı geri getir", onclick: async () => {
    if (!np.ok()) return (err.textContent = "Parolalar aynı değil.");
    go.disabled = true;
    err.textContent = "";
    try {
      await invoke("restore_words", { words: words.value, passphrase: np.p1.value });
      closeModal();
      await showMain();
      toast("Hesabın geri geldi. Kişilerini kartlarıyla yeniden ekle.");
    } catch (e) {
      err.textContent = String(e);
    } finally {
      go.disabled = false;
    }
  } });
  showModal("Kurtarma kelimeleriyle geri yükle",
    el("p", { cls: "hint", text: "Aynı token ve aynı Tor adresi geri gelir. Kişiler ve mesajlar kelimelerde yoktur: kişilerini kartlarıyla yeniden ekle (seni tanımaya devam ederler). Hepsini geri almak için şifreli yedek kullan." }),
    words, np.p1, np.meter, np.p2, err, go);
  words.focus();
});

$("unlock-form").addEventListener("submit", (ev) => {
  ev.preventDefault();
  withBusy(() => invoke("unlock", { passphrase: $("unlock-pass").value }));
  $("unlock-pass").value = "";
});

// ─────────────────────────────── main screen ───────────────────────────────

async function showMain() {
  $("lock").classList.add("hidden");
  $("main").classList.remove("hidden");
  $("create-pass").value = $("create-pass2").value = "";
  const st = await invoke("status");
  if (!st.unlocked) return showLock();
  state.blur = st.config.blur;
  $("me-token").textContent = st.token;
  $("my-presence").value = st.presence || "online";
  renderNet(st.net);
  await refreshSidebar();
}

let netSeq = -1;
function renderNet(net) {
  // Live updates and status replies can arrive out of order; keep the newest.
  if (net.seq < netSeq) return;
  netSeq = net.seq;
  const lan = $("net-lan");
  lan.textContent = `Yerel ağ: ${net.lan_peers}`;
  lan.classList.toggle("on", net.lan_peers > 0);
  const tor = $("net-tor");
  const torText = { off: "kapalı", starting: "başlıyor…", bootstrapping: "bağlanıyor…", blocked: "engelli ⚠", ready: `hazır · ${net.tor_peers} kişi`, error: "hata" };
  tor.textContent = `Tor: ${torText[net.tor] || net.tor}`;
  tor.title = net.tor_detail || "";
  tor.classList.toggle("on", net.tor === "ready");
  // When Tor looks blocked, a click on the pill opens the bridge settings.
  tor.classList.toggle("warn", net.tor === "blocked" || net.tor === "error");
}
$("my-presence").addEventListener("change", async (ev) => {
  await call("set_presence", { presence: ev.target.value });
  const msg = { online: "Durumun: Çevrimiçi", busy: "Durumun: Meşgul", invisible: "Görünmezsin: kişilerin seni çevrimdışı görür ve ✓✓ almaz." };
  toast(msg[ev.target.value]);
});

const PRESENCE_TEXT = { online: "Çevrimiçi", busy: "Meşgul", offline: "Çevrimdışı" };
function presenceOf(token) {
  const c = state.contacts.find((x) => x.token === token);
  return c && c.status === "Accepted" ? c.presence : null;
}
function dot(presence) {
  const d = el("span", { cls: "dot" + (presence ? ` ${presence}` : "") });
  if (presence) d.title = PRESENCE_TEXT[presence];
  return d;
}

$("net-tor").addEventListener("click", () => {
  if ($("net-tor").classList.contains("warn")) $("settings-btn").click();
});

async function refreshSidebar() {
  [state.contacts, state.groups, state.convs] = await Promise.all([
    invoke("contacts"), invoke("groups"), invoke("conversations"),
  ]);
  renderRequests();
  renderConversations();
  if (state.current) renderChatHeader();
}

function isVerified(token) {
  const c = state.contacts.find((x) => x.token === token);
  return !!(c && c.verified);
}

function renderRequests() {
  const box = $("requests");
  box.replaceChildren();
  for (const c of state.contacts.filter((x) => x.status === "Request")) {
    box.append(
      el("div", { cls: "request" },
        el("strong", { text: "Yeni kişi isteği" }),
        el("span", { cls: "mono", text: c.token }),
        el("span", { cls: "unverified", text: "⚠ Doğrulanmamış yeni kişi. Tanıdığın biri gibi görünüyorsa token'ını ondan yüz yüze teyit et: anahtarı değişen biri de yeni bir kişi olarak gelir." }),
        el("div", { cls: "row" },
          el("button", { text: "Aç", onclick: () => openConversation({ Direct: c.token }) }),
          el("button", { text: "Kabul et", onclick: () => contactAction(c.token, "accept") }),
          el("button", { cls: "danger", text: "Engelle", onclick: () => contactAction(c.token, "block") }),
        ),
      ),
    );
  }
}

function previewOf(m) {
  if (!m) return "Henüz mesaj yok";
  const who = m.from ? "" : "Sen: ";
  const c = m.content;
  if (c.Text !== undefined) return who + c.Text;
  if (c.Attachment) return who + (c.Attachment.mime.startsWith("image/") ? "📷 Fotoğraf" : `📎 ${c.Attachment.name}`);
  if (c.TimerChanged) return `⏱ Süre: ${timerLabel(c.TimerChanged.secs)}`;
  return "";
}

function renderConversations() {
  const list = $("conv-list");
  list.replaceChildren();
  for (const s of state.convs) {
    const isGroup = s.conversation.Group !== undefined;
    const li = el("li", { onclick: () => openConversation(s.conversation) },
      el("span", { cls: "title" },
        isGroup ? null : dot(presenceOf(s.conversation.Direct)),
        el("span", { text: (isGroup ? "👥 " : "") + s.title }),
        !isGroup && isVerified(s.conversation.Direct) ? el("span", { cls: "verified", text: "✓", title: "Doğrulandı" }) : null,
        s.timer ? el("span", { cls: "badge", text: `⏱ ${timerLabel(s.timer)}` }) : null),
      el("span", { cls: "preview", text: previewOf(s.last) }),
    );
    if (same(s.conversation, state.current)) li.classList.add("active");
    list.append(li);
  }
}

// ─────────────────────────────── conversation ───────────────────────────────

async function openConversation(conv) {
  state.current = conv;
  $("empty").classList.add("hidden");
  $("chat-view").classList.remove("hidden");
  renderConversations();
  renderChatHeader();
  const msgs = await call("messages", { conversation: conv });
  const box = $("messages");
  box.replaceChildren();
  for (const m of msgs) box.append(renderMessage(m));
  box.scrollTop = box.scrollHeight;
  $("text").focus();
}

function renderChatHeader() {
  const conv = state.current;
  const summary = state.convs.find((s) => same(s.conversation, conv));
  if (conv.Direct) {
    $("chat-name").textContent = contactName(conv.Direct);
    const p = presenceOf(conv.Direct);
    $("chat-dot").className = "dot" + (p ? ` ${p}` : "");
    const v = isVerified(conv.Direct) ? "✓ doğrulandı" : "doğrulanmadı";
    $("chat-sub").textContent = [p ? PRESENCE_TEXT[p] : null, v, conv.Direct].filter(Boolean).join(" · ");
  } else {
    const g = state.groups.find((x) => x.id === conv.Group);
    $("chat-dot").className = "dot";
    $("chat-name").textContent = g ? g.name : "Grup";
    $("chat-sub").textContent = g ? `${g.members.length} üye` : "";
  }
  $("timer-select").value = String(summary ? summary.timer : 0);
}

function renderMessage(m) {
  const c = m.content;
  if (c.TimerChanged) {
    const who = m.from ? contactName(m.from) : "Sen";
    const t = c.TimerChanged.secs;
    return el("div", { cls: "system", text: t ? `⏱ ${who} kaybolan mesaj süresini ${timerLabel(t)} yaptı` : `⏱ ${who} kaybolan mesajları kapattı` });
  }
  const box = el("div", { cls: "msg" + (m.from ? "" : " mine") });
  box.dataset.id = m.id;
  if (m.from && state.current && state.current.Group) box.append(el("div", { cls: "from", text: contactName(m.from) }));
  if (c.Text !== undefined) box.append(document.createTextNode(c.Text));
  if (c.Attachment) box.append(renderAttachment(m, c.Attachment));
  const meta = [fmtTime(m.sent_at)];
  if (!m.from) meta.push(m.status === "Delivered" ? "✓✓" : "✓");
  if (m.expires_at) meta.push("⏱");
  const metaEl = el("div", { cls: "meta", text: meta.join(" · ") });
  if (state.progress[m.id]) metaEl.textContent += ` · ${state.progress[m.id]}`;
  box.append(metaEl);
  box.addEventListener("contextmenu", (ev) => {
    ev.preventDefault();
    confirmDelete(m);
  });
  return box;
}

function renderAttachment(m, a) {
  const wrap = el("div");
  const isImage = a.mime.startsWith("image/");
  if (isImage) {
    const img = el("img", { cls: "photo" });
    img.alt = "Fotoğraf";
    if (a.thumbnail) img.src = bytesToDataUrl(a.thumbnail, "image/jpeg");
    if (a.complete) loadImage(a.attachment_id, a.mime).then((url) => url && (img.src = url));
    img.addEventListener("click", () => openPhoto(a));
    wrap.append(img);
  } else {
    wrap.append(el("div", { cls: "file" },
      el("span", { text: `📎 ${a.name} (${fmtSize(a.size)})` }),
      a.complete ? el("button", { text: "Kaydet", onclick: () => saveAttachment(a) }) : el("span", { cls: "hint", text: m.from ? "iniyor…" : "" }),
    ));
  }
  if (!a.complete && m.from && isImage) wrap.append(el("div", { cls: "hint", text: "Önizleme · tam fotoğraf iniyor…" }));
  if (a.caption) wrap.append(el("div", { text: a.caption }));
  return wrap;
}

async function loadImage(id, mime) {
  if (state.imageCache[id]) return state.imageCache[id];
  const b64 = await invoke("attachment_data", { attachmentId: id }).catch(() => null);
  if (!b64) return null;
  return (state.imageCache[id] = `data:${mime};base64,${b64}`);
}

async function openPhoto(a) {
  const url = a.complete ? await loadImage(a.attachment_id, a.mime) : null;
  if (!url) return;
  const img = el("img", { cls: "photo-full" });
  img.src = url;
  showModal("Fotoğraf", img, el("button", { text: "Kaydet", onclick: () => saveAttachment(a) }));
}

async function saveAttachment(a) {
  const dest = await T.dialog.save({ defaultPath: a.name });
  if (!dest) return;
  await call("save_attachment", { attachmentId: a.attachment_id, dest });
  toast("Kaydedildi.");
}

async function confirmDelete(m) {
  const ok = await T.dialog.ask("Bu mesaj sadece bu cihazdan silinsin mi?", { title: "Mesajı sil", kind: "warning" });
  if (!ok) return;
  await call("delete_message", { conversation: state.current, id: m.id });
  document.querySelector(`.msg[data-id="${m.id}"]`)?.remove();
  refreshSidebar();
}

function appendMessage(m) {
  if (!same(m.conversation, state.current)) return;
  const box = $("messages");
  const near = box.scrollHeight - box.scrollTop - box.clientHeight < 120;
  box.append(renderMessage(m));
  if (near || !m.from) box.scrollTop = box.scrollHeight;
}

// composer
const text = $("text");
text.addEventListener("keydown", (ev) => {
  if (ev.key === "Enter" && !ev.shiftKey) {
    ev.preventDefault();
    $("composer").requestSubmit();
  }
});
text.addEventListener("input", () => {
  text.style.height = "auto";
  text.style.height = Math.min(text.scrollHeight, 160) + "px";
});
$("composer").addEventListener("submit", async (ev) => {
  ev.preventDefault();
  const value = text.value.trim();
  if (!value || !state.current) return;
  const m = await call("send_text", { conversation: state.current, text: value });
  text.value = "";
  text.style.height = "auto";
  appendMessage(m);
  refreshSidebar();
});
$("attach-btn").addEventListener("click", async () => {
  if (!state.current) return;
  const path = await T.dialog.open({ multiple: false, directory: false });
  if (!path) return;
  toast("Şifreleniyor ve gönderiliyor…");
  const m = await call("send_file", { conversation: state.current, path, caption: "" });
  appendMessage(m);
  refreshSidebar();
});
$("timer-select").addEventListener("change", async (ev) => {
  const secs = Number(ev.target.value);
  const m = await call("set_timer", { conversation: state.current, secs });
  appendMessage(m);
  refreshSidebar();
});

// ─────────────────────────────── modals ───────────────────────────────

function showModal(title, ...content) {
  $("modal-title").textContent = title;
  $("modal-body").replaceChildren(...content);
  $("modal").classList.remove("hidden");
}
function closeModal() {
  $("modal").classList.add("hidden");
}
$("modal-close").addEventListener("click", closeModal);
$("modal").addEventListener("click", (ev) => ev.target === $("modal") && closeModal());
document.addEventListener("keydown", (ev) => ev.key === "Escape" && closeModal());

async function showProfile() {
  const p = await call("profile");
  const qr = el("div", { cls: "qr" });
  // The QR SVG is generated locally from our own card – not from others.
  qr.innerHTML = p.qr_svg;
  const copy = el("button", { cls: "primary", text: "Kartımı kopyala", onclick: async () => {
    await navigator.clipboard.writeText(p.card);
    toast("Kartın kopyalandı. Sadece güvendiğin kişilerle paylaş.");
  } });
  showModal("Profilim",
    el("p", { cls: "hint", text: "Token kullanıcı adın. Arkadaşınla yüz yüze ya da telefonda karşılaştırarak doğru kişiyi eklediğinizden emin olun." }),
    el("div", { cls: "token-big mono", text: p.token }),
    qr,
    el("p", { cls: "hint", text: "Kişi kartın (QR kodun içeriği). Bunu arkadaşına gönder; o da kendi PipPop'una yapıştırsın." }),
    el("div", { cls: "card-text mono", text: p.card }),
    copy,
    el("p", { cls: "hint", text: p.onion ? "✓ Kartında Tor adresin var: arkadaşların seni farklı şehirlerden de bulabilir." : "Tor adresin henüz hazır değil. Hazır olunca kartın otomatik güncellenir ve kişilerine iletilir." }),
  );
}
$("me-token").addEventListener("click", showProfile);

$("add-contact-btn").addEventListener("click", () => {
  const card = el("textarea");
  card.rows = 5;
  card.placeholder = "Arkadaşının kişi kartını buraya yapıştır (pippop2.… ile başlar)";
  const nick = el("input");
  nick.placeholder = "Takma ad (sadece sende görünür)";
  const err = el("p", { cls: "error" });
  const add = el("button", { cls: "primary", text: "Ekle", onclick: async () => {
    try {
      const token = await invoke("add_contact", { card: card.value, nickname: nick.value });
      closeModal();
      await refreshSidebar();
      openConversation({ Direct: token });
      toast(`${token} eklendi. Token'ı arkadaşınla karşılaştırmayı unutma.`);
    } catch (e) {
      err.textContent = String(e);
    }
  } });
  showModal("Kişi ekle", card, nick, err, add,
    el("p", { cls: "hint", text: "Sadece bir tarafın eklemesi yeterli: ilk mesajında kartın da gider, karşı taraf isteği kabul eder." }));
  card.focus();
});

$("new-group-btn").addEventListener("click", () => {
  const name = el("input");
  name.placeholder = "Grup adı";
  const accepted = state.contacts.filter((c) => c.status === "Accepted");
  const boxes = accepted.map((c) => {
    const cb = el("input");
    cb.type = "checkbox";
    cb.value = c.token;
    return el("label", { cls: "check" }, cb, el("span", { text: contactName(c.token) }));
  });
  const create = el("button", { cls: "primary", text: "Grubu oluştur", onclick: async () => {
    const members = boxes.map((b) => b.querySelector("input")).filter((i) => i.checked).map((i) => i.value);
    const g = await call("create_group", { name: name.value, members });
    closeModal();
    await refreshSidebar();
    openConversation({ Group: g.id });
  } });
  showModal("Yeni grup", name,
    accepted.length ? el("div", {}, ...boxes) : el("p", { cls: "hint", text: "Önce kişi eklemelisin." }),
    create,
    el("p", { cls: "hint", text: "Yönetici sensin. Üye listesi senin imzanla korunur; en fazla 32 üye." }));
  name.focus();
});

$("chat-menu-btn").addEventListener("click", () => {
  const conv = state.current;
  if (!conv) return;
  if (conv.Direct) {
    const c = state.contacts.find((x) => x.token === conv.Direct);
    const nick = el("input");
    nick.value = c ? c.nickname : "";
    nick.placeholder = "Takma ad";
    showModal("Kişi",
      el("div", { cls: "token-big mono", text: conv.Direct }),
      el("p", { cls: "hint", text: "Bu token'ı arkadaşının kendi uygulamasında gördüğüyle yüz yüze (ya da sesini tanıdığın bir telefon görüşmesinde) karşılaştır. Aynıysa aradaki kimse yok demektir; kişiyi \"doğrulandı\" olarak işaretle." }),
      c && c.verified
        ? el("div", { cls: "row" },
            el("span", { cls: "verified", text: "✓ Doğrulandı" }),
            el("button", { text: "Doğrulamayı kaldır", onclick: () => contactAction(conv.Direct, "unverify").then(closeModal) }))
        : el("button", { cls: "primary", text: "✓ Token aynı, doğrulandı olarak işaretle", onclick: () => contactAction(conv.Direct, "verify").then(() => { closeModal(); toast("Kişi doğrulandı."); }) }),
      nick,
      el("div", { cls: "row" },
        el("button", { text: "Adı kaydet", onclick: () => contactAction(conv.Direct, "rename", nick.value).then(closeModal) }),
        c && c.status !== "Accepted" ? el("button", { text: "Kabul et", onclick: () => contactAction(conv.Direct, "accept").then(closeModal) }) : null,
        el("button", { text: "Sohbeti temizle", onclick: () => clearConversation() }),
        el("button", { cls: "danger", text: "Engelle", onclick: () => contactAction(conv.Direct, "block").then(closeModal) }),
        el("button", { cls: "danger", text: "Kişiyi sil", onclick: () => removeContact(conv.Direct) }),
      ));
  } else {
    showGroupInfo(conv.Group);
  }
});

function showGroupInfo(id) {
  const g = state.groups.find((x) => x.id === id);
  if (!g) return;
  const rows = g.members.map((t) => el("div", { cls: "member" },
    el("span", { text: (t === g.admin ? "★ " : "") + contactName(t) + (t === $("me-token").textContent ? " (sen)" : "") }),
    g.i_am_admin && t !== g.admin ? el("button", { cls: "danger", text: "Çıkar", onclick: async () => {
      await call("update_group", { groupId: id, add: [], remove: [t] });
      closeModal();
      refreshSidebar();
    } }) : null));
  const addable = state.contacts.filter((c) => c.status === "Accepted" && !g.members.includes(c.token));
  const select = el("select");
  for (const c of addable) {
    const o = el("option", { text: contactName(c.token) });
    o.value = c.token;
    select.append(o);
  }
  showModal(g.name,
    el("p", { cls: "hint", text: `${g.members.length} üye · ★ yönetici` }),
    ...rows,
    g.i_am_admin && addable.length ? el("div", { cls: "row" }, select, el("button", { text: "Üye ekle", onclick: async () => {
      await call("update_group", { groupId: id, add: [select.value], remove: [] });
      closeModal();
      refreshSidebar();
    } })) : null,
    el("div", { cls: "row" },
      el("button", { text: "Sohbeti temizle", onclick: () => clearConversation() }),
      el("button", { cls: "danger", text: "Gruptan çık", onclick: async () => {
        if (!(await T.dialog.ask("Gruptan çıkmak istiyor musun?", { kind: "warning" }))) return;
        await call("leave_group", { groupId: id });
        closeModal();
        state.current = null;
        $("chat-view").classList.add("hidden");
        $("empty").classList.remove("hidden");
        refreshSidebar();
      } })));
}

async function contactAction(token, action, nickname) {
  await call("contact_action", { tokenStr: token, action, nickname: nickname ?? null });
  await refreshSidebar();
}

async function removeContact(token) {
  if (!(await T.dialog.ask("Kişi ve tüm sohbet bu cihazdan silinsin mi?", { kind: "warning" }))) return;
  await contactAction(token, "remove");
  closeModal();
  state.current = null;
  $("chat-view").classList.add("hidden");
  $("empty").classList.remove("hidden");
}

async function clearConversation() {
  if (!(await T.dialog.ask("Bu sohbetin tüm mesajları bu cihazdan silinsin mi?", { kind: "warning" }))) return;
  await call("clear_conversation", { conversation: state.current });
  closeModal();
  openConversation(state.current);
  refreshSidebar();
}

$("settings-btn").addEventListener("click", async () => {
  const st = await invoke("status");
  const receipts = await invoke("receipts_enabled");
  const mk = (label, checked, help) => {
    const cb = el("input");
    cb.type = "checkbox";
    cb.checked = checked;
    return [cb, el("label", { cls: "check" }, cb, el("span", {}, el("strong", { text: label }), el("br"), el("span", { cls: "hint", text: help })))];
  };
  const [lan, lanRow] = mk("Yerel ağ (Wi-Fi/kablo)", st.config.lan, "Aynı ağdaki PipPop'larla doğrudan ve mesh üzerinden konuş.");
  const [tor, torRow] = mk("Tor", st.config.tor, "Farklı yerlerdeki kişilerine IP adresin gizli kalarak ulaş.");
  const [rec, recRow] = mk("Okundu/iletildi bilgisi", receipts, "Mesaj eline ulaşınca göndericiye ✓✓ gönder.");
  const bridges = el("textarea", { cls: "mono" });
  bridges.rows = 3;
  bridges.placeholder = "webtunnel [2001:db8::1]:443 ABCD… url=https://… ver=0.0.1";
  bridges.value = (st.config.bridges || []).join("\n");
  const bridgeErr = el("p", { cls: "error" });
  const opt = (sel, items, value) => {
    for (const [v, t] of items) {
      const o = el("option", { text: t });
      o.value = String(v);
      sel.append(o);
    }
    sel.value = String(value);
    return sel;
  };
  const autoLock = opt(el("select"), [[5, "5 dakika"], [15, "15 dakika"], [60, "1 saat"], [0, "Kapalı"]], st.config.auto_lock_mins);
  const wipeAfter = opt(el("select"), [[0, "Kapalı"], [5, "5 yanlış parolada"], [10, "10 yanlış parolada"], [20, "20 yanlış parolada"]], st.config.wipe_after);
  const wipeWarn = el("p", { cls: "warn", text: "Dikkat: Bu sayıda yanlış parola art arda girilirse bu cihazdaki tüm PipPop verileri geri dönülmez şekilde silinir. Parolanı unutursan ya da biri bilerek yanlış girerse de silinir. Şifreli yedeğin veya kurtarma kelimelerin yoksa hiçbir şey geri gelmez." });
  const syncWarn = () => wipeWarn.classList.toggle("hidden", wipeAfter.value === "0");
  wipeAfter.addEventListener("change", syncWarn);
  syncWarn();
  const [blur, blurRow] = mk("Arka planda gizle", st.config.blur, "Başka bir pencereye geçince PipPop'un içeriği bulanıklaşır.");
  const labeled = (label, help, ctl) => el("label", { cls: "field" }, el("strong", { text: label }), help ? el("span", { cls: "hint", text: help }) : null, ctl);
  const securityBox = el("div", { cls: "section" },
    el("strong", { text: "Kilit" }),
    labeled("Otomatik kilit", "Bu kadar süre kullanılmazsa ekran kilitlenir; mesajlar arka planda gelmeye devam eder.", autoLock),
    labeled("Yanlış parolada her şeyi sil", null, wipeAfter), wipeWarn,
    blurRow);
  const bridgeBox = el("div", { cls: "bridges" },
    el("strong", { text: "Tor köprüleri (Tor engelliyse)" }),
    el("p", { cls: "hint", text: "Tor'a doğrudan bağlanamıyorsan WebTunnel köprüsü ekle: trafiğin sıradan bir HTTPS web sitesi ziyareti gibi görünür. Köprü almak için: bridges.torproject.org adresinde \"webtunnel\" seç ya da Telegram'da @GetBridgesBot. Her satıra bir köprü. Boş bırakırsan Tor'a doğrudan bağlanılır." }),
    bridges, bridgeErr);
  showModal("Ayarlar", lanRow, torRow, bridgeBox, recRow, securityBox,
    el("button", { cls: "primary", text: "Kaydet", onclick: async () => {
      try {
        await invoke("set_security", { autoLockMins: Number(autoLock.value), wipeAfter: Number(wipeAfter.value), blur: blur.checked });
        state.blur = blur.checked;
        await invoke("set_config", { lan: lan.checked, tor: tor.checked, receipts: rec.checked, bridges: bridges.value });
      } catch (e) {
        bridgeErr.textContent = String(e);
        return;
      }
      closeModal();
      toast("Ayarlar kaydedildi.");
    } }),
    el("p", { cls: "hint", text: st.net.onion ? `Tor adresin: ${st.net.onion}` : "" }),
    el("div", { cls: "section" },
      el("strong", { text: "Hesap ve güvenlik" }),
      el("div", { cls: "row" },
        el("button", { text: "💾 Şifreli yedek al", onclick: showBackup }),
        el("button", { text: "🔑 Kurtarma kelimeleri", onclick: () => askPassword("Kurtarma kelimeleri", showWords) }),
        el("button", { text: "🚨 Panik parolası", onclick: showPanic }),
        el("button", { cls: "danger", text: "🗑 Her şeyi sil", onclick: showWipe }),
      )),
    el("div", { cls: "row" },
      el("button", { text: "🔒 Kilitle", onclick: async () => {
        await invoke("lock");
        showLock();
      } }),
      el("button", { text: "ℹ Hakkında", onclick: () => showAbout(st.version) })),
    el("p", { cls: "hint", text: "PipPop açık kaynaklıdır (GPL-3.0). Sunucu yok; verilerin sadece bu cihazda, şifreli." }));
});

// ─────────────────────────── account & safety ───────────────────────────

// Ask for the account password, then run `fn(password)`; errors stay in the dialog.
function askPassword(title, fn, hint) {
  const pw = passInput("Hesap parolan", "current-password");
  const err = el("p", { cls: "error" });
  const ok = el("button", { cls: "primary", text: "Devam", onclick: async () => {
    ok.disabled = true;
    err.textContent = "";
    try {
      await fn(pw.value);
    } catch (e) {
      err.textContent = String(e);
    } finally {
      ok.disabled = false;
    }
  } });
  pw.addEventListener("keydown", (ev) => ev.key === "Enter" && ok.click());
  showModal(title, hint ? el("p", { cls: "hint", text: hint }) : null, pw, err, ok);
  pw.focus();
}

async function showWords(password) {
  const words = (await invoke("recovery_words", { passphrase: password })).split(" ");
  const grid = el("div", { cls: "words mono" },
    ...words.map((w, i) => el("span", {}, el("b", { text: `${i + 1}.` }), w)));
  showModal("Kurtarma kelimelerin",
    el("p", { cls: "hint", text: "Bu 24 kelimeyi kâğıda yaz ve güvenli bir yerde sakla. Bilgisayarın bozulursa ya da format atarsan aynı token ve aynı Tor adresiyle geri dönersin." }),
    grid,
    el("p", { cls: "warn", text: "Kelimeleri bilen herkes senin yerine geçebilir. Fotoğrafını çekme, kimseyle paylaşma. Kişilerin ve mesajların kelimelerde yoktur; onlar için şifreli yedek al." }),
    el("button", { cls: "primary", text: "Yazdım", onclick: closeModal }));
}

function showBackup() {
  const bp = newPassFields();
  bp.p1.placeholder = "Yedek parolası (en az 12 karakter)";
  bp.p2.placeholder = "Yedek parolasını tekrar yaz";
  const filesBox = el("input");
  filesBox.type = "checkbox";
  filesBox.checked = true;
  const err = el("p", { cls: "error" });
  const go = el("button", { cls: "primary", text: "Yedeği kaydet", onclick: async () => {
    if (!bp.ok()) return (err.textContent = "Parolalar aynı değil.");
    const strength = await invoke("password_strength", { password: bp.p1.value });
    if (!strength.ok) return (err.textContent = `Parola yeterince güçlü değil. ${strength.hint}`);
    const d = new Date().toISOString().slice(0, 10);
    const dest = await T.dialog.save({ defaultPath: `pippop-yedek-${d}.pipbackup`, filters: [{ name: "PipPop yedeği", extensions: ["pipbackup"] }] });
    if (!dest) return;
    go.disabled = true;
    err.textContent = "";
    try {
      await invoke("export_backup", { dest, backupPassword: bp.p1.value, includeFiles: filesBox.checked });
      closeModal();
      toast("Şifreli yedek kaydedildi.");
    } catch (e) {
      err.textContent = String(e);
    } finally {
      go.disabled = false;
    }
  } });
  showModal("Şifreli yedek",
    el("p", { cls: "hint", text: "Kişilerin, grupların, mesajların ve anahtarların tek bir şifreli dosyaya yazılır. Dosyayı USB belleğe ya da istediğin yere koyabilirsin: yedek parolası olmadan kimse açamaz." }),
    bp.p1, bp.meter, bp.p2,
    el("label", { cls: "check" }, filesBox, el("span", { text: "Fotoğrafları ve dosyaları da ekle" })),
    el("p", { cls: "warn", text: "Yedek parolasını unutursan yedek açılamaz. Yedeği geri yükleyince şifreli oturumlar kendiliğinden yenilenir; eski yedek de güvenle kullanılabilir, ama yedekten sonraki mesajlar gelmez." }),
    err, go);
  bp.p1.focus();
}

function showPanic() {
  const acc = passInput("Hesap parolan", "current-password");
  const pp = newPassFields();
  pp.p1.placeholder = "Panik parolası (hesap parolasından farklı)";
  pp.p2.placeholder = "Panik parolasını tekrar yaz";
  const err = el("p", { cls: "error" });
  const run = async (btn, fn) => {
    btn.disabled = true;
    err.textContent = "";
    try {
      await fn();
    } catch (e) {
      err.textContent = String(e);
    } finally {
      btn.disabled = false;
    }
  };
  const set = el("button", { cls: "primary", text: "Panik parolasını kaydet", onclick: () => run(set, async () => {
    if (!pp.ok()) throw "Panik parolaları aynı değil.";
    await invoke("set_panic_password", { passphrase: acc.value, panic: pp.p1.value });
    closeModal();
    toast("Panik parolası kaydedildi.");
  }) });
  const clear = el("button", { text: "Panik parolasını kaldır", onclick: () => run(clear, async () => {
    await invoke("clear_panic_password", { passphrase: acc.value });
    closeModal();
    toast("Panik parolası kaldırıldı.");
  }) });
  showModal("Panik parolası",
    el("p", { cls: "hint", text: "Açılışta parola yerine panik parolası yazılırsa PipPop her şeyi sessizce siler ve bu parolayla boş, yeni bir hesap açar. Hiçbir uyarı göstermez; uygulama hiç kullanılmamış gibi görünür." }),
    el("p", { cls: "warn", text: "Silinen veriler geri gelmez (şifreli yedeğin ya da kurtarma kelimelerin yoksa). Panik parolasının ayarlanıp ayarlanmadığı dışarıdan anlaşılmaz." }),
    acc, pp.p1, pp.meter, pp.p2, err, el("div", { cls: "row" }, set, clear));
  acc.focus();
}

function showWipe() {
  askPassword("Her şeyi sil", async (pw) => {
    if (!(await T.dialog.ask("Hesabın, kişilerin, mesajların ve dosyaların bu cihazdan kalıcı olarak silinecek. Emin misin?", { kind: "warning", okLabel: "Her şeyi sil", cancelLabel: "Vazgeç" }))) return;
    await invoke("wipe_everything", { passphrase: pw });
  }, "Hesap parolanı yazınca bu cihazdaki tüm PipPop verileri silinir ve uygulama yeniden başlar. Kişilerin seni hâlâ ekli görür ama mesajları sana ulaşmaz.");
}

function showAbout(version) {
  const p = (b, t) => el("p", {}, el("strong", { text: b }), t ? " " + t : "");
  const ul = (...items) => el("ul", {}, ...items.map((t) => el("li", { text: t })));
  const box = el("div", { cls: "about" },
    p("Mesajlarını sadece sen ve karşı taraf okuyabilirsiniz.", "Her mesaj ayrı bir anahtarla uçtan uca şifrelenir; anahtar kullanıldıktan sonra silinir. Yol üstündeki hiç kimse, biz dahil, mesajlarını okuyamaz. Bir anahtar bir gün çalınsa bile eski mesajların güvende kalır."),
    p("Kuantum bilgisayarlara karşı ek koruma.", "Mesajların iki kez şifrelenir: bugünün güvenilir yöntemiyle ve gelecekteki kuantum bilgisayarlara dayanıklı yeni standartla. Bugün kaydedilen trafiği ileride çözmek isteyen biri ikisini birden kırmak zorunda kalır."),
    p("Sunucu yok, kimlik bilgisi yok.", "Telefon, e-posta, isim istemiyoruz. Mesajlar cihazdan cihaza, yerel ağ ve Tor üzerinden gider. IP adresin gizli kalır, kimin kiminle konuştuğu görünmez."),
    p("Mesajın kaybolmaz.", "Karşı taraf alana kadar mesajın cihazında bekler ve fırsat bulunca tekrar gönderilir. Diğer PipPop kullanıcıları mesajını taşıyabilir ama açamaz."),
    p("Cihazın da korunur."),
    ul("Tüm verilerin güçlü parolanla şifreli; parola tahmin denemeleri kasıtlı olarak yavaşlatılır.",
      "Yanlış parolalarda uygulama giderek daha uzun süre kilitlenir. İstersen belirli sayıda yanlış denemede her şeyi silebilir.",
      "Kullanmadığında kendini kilitler.",
      "Çoğu ekran görüntüsü, ekran kaydı ve ekran paylaşımında pencere görünmez.",
      "Panik parolası her şeyi sessizce siler."),
    p("Doğru kişiyle konuştuğundan emin ol.", "Arkadaşının token'ını yüz yüze karşılaştırıp kişiyi \"doğrulandı\" olarak işaretle. Token, anahtarının parmak izidir: anahtarı bir gün değişirse karşına yeni ve doğrulanmamış bir kişi olarak çıkar, seni uyarırız."),
    p("Açık kaynak (GPL-3.0).", "Nasıl çalıştığını herkes inceleyebilir."),
    el("h4", { text: "Bilmen gerekenler" }),
    ul("Bağımsız güvenlik denetimi henüz yapılmadı.",
      "Virüslü veya ele geçirilmiş bir cihazı hiçbir uygulama koruyamaz.",
      "Karşı taraf ekranı telefonla fotoğraflayabilir veya mesajı başka yere yazabilir. Kime güvendiğine dikkat et.",
      "Parolanı, kurtarma kelimelerini ve yedek parolanı unutursan hesabın geri getirilemez. Bunları bilen bir sunucu yok."),
    el("p", { cls: "hint", text: `Sürüm ${version}` }));
  showModal("PipPop – Secure Messenger", box);
}

// ─────────────────────── auto lock & background blur ───────────────────────

// Any use of the window restarts the idle timer (at most every 15 s).
let lastTouch = 0;
for (const ev of ["mousemove", "mousedown", "keydown", "wheel", "touchstart"]) {
  document.addEventListener(ev, () => {
    if ($("main").classList.contains("hidden")) return;
    const now = Date.now();
    if (now - lastTouch < 15000) return;
    lastTouch = now;
    invoke("touch").catch(() => {});
  }, { passive: true });
}

function setBlurred(on) {
  document.body.classList.toggle("blurred", on && !!state.blur && !$("main").classList.contains("hidden"));
}
window.addEventListener("blur", () => setBlurred(true));
window.addEventListener("focus", () => setBlurred(false));
document.addEventListener("visibilitychange", () => setBlurred(document.hidden));

// ─────────────────────────────── live events ───────────────────────────────

async function onEvent(e) {
  switch (e.type) {
    case "message":
      appendMessage(e);
      break;
    case "delivered":
      if (same(e.conversation, state.current)) {
        for (const id of e.ids) {
          const meta = document.querySelector(`.msg[data-id="${id}"] .meta`);
          if (meta && !meta.textContent.includes("✓✓")) meta.textContent = meta.textContent.replace("✓", "✓✓");
        }
      }
      break;
    case "attachment_progress":
      state.progress[e.message_id] = `${e.received}/${e.total}`;
      if (same(e.conversation, state.current)) {
        const meta = document.querySelector(`.msg[data-id="${e.message_id}"] .meta`);
        if (meta) meta.textContent = meta.textContent.replace(/ · \d+\/\d+$/, "") + ` · ${e.received}/${e.total}`;
      }
      break;
    case "attachment_complete":
      delete state.progress[e.message_id];
      if (same(e.conversation, state.current)) openConversation(state.current);
      break;
    case "contact_request":
      toast("Yeni kişi isteği geldi.");
      break;
    case "group_joined":
      toast(`"${e.name}" grubuna eklendin.`);
      break;
    case "group_removed":
      toast("Bir gruptan çıkarıldın.");
      break;
  }
  refreshSidebar();
}

async function boot() {
  await T.event.listen("pippop://event", (ev) => onEvent(ev.payload));
  await T.event.listen("pippop://status", (ev) => renderNet(ev.payload));
  await T.event.listen("pippop://locked", () => showLock());
  await T.event.listen("pippop://removed", (ev) => {
    for (const r of ev.payload) document.querySelector(`.msg[data-id="${r.id}"]`)?.remove();
    refreshSidebar();
  });
  const st = await invoke("status");
  if (st.unlocked) showMain();
  else showLock();
}

boot();
