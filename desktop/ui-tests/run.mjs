// UI tests: the real page (desktop/ui) in a headless browser, with a fake
// Tauri back end (mock.js). Run: node desktop/ui-tests/run.mjs
// Needs Playwright with Chromium (CI installs them; see core.yml).
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import { readFileSync } from "node:fs";
import path from "node:path";

const require = createRequire(import.meta.url);
const { chromium } = require("playwright");
const here = path.dirname(fileURLToPath(import.meta.url));
const page_url = "file://" + path.resolve(here, "../ui/index.html");
const mock = readFileSync(path.join(here, "mock.js"), "utf8");

const DESKTOP = { viewport: { width: 1100, height: 720 } };
const PHONE = {
  viewport: { width: 390, height: 800 }, hasTouch: true, isMobile: true,
  userAgent: "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15",
};

const tests = [];
const test = (name, device, fn) => tests.push({ name, device, fn });
function assert(ok, what) {
  if (!ok) throw new Error(what);
}

async function open(browser, device) {
  const ctx = await browser.newContext(device);
  const page = await ctx.newPage();
  const errors = [];
  page.on("pageerror", (e) => errors.push(e.message));
  await ctx.addInitScript(mock);
  await page.goto(page_url);
  await page.waitForFunction(() => document.querySelectorAll("#conv-list li").length > 0);
  return { ctx, page, errors };
}
const calls = (page, cmd) => page.evaluate((c) => window.__calls.filter((x) => x[0] === c).length, cmd);
const openChat = async (page) => {
  await page.click("#conv-list li");
  await page.waitForSelector("#messages .msg");
};

// ───────────────────────────── basics ─────────────────────────────

for (const [label, device] of [["computer", DESKTOP], ["phone", PHONE]]) {
  test(`starts without errors (${label})`, device, async ({ page }) => {
    await openChat(page);
    await page.evaluate(() => openSettings("privacy"));
  });
}

test("computer: Enter sends, Shift+Enter starts a new line", DESKTOP, async ({ page }) => {
  await openChat(page);
  await page.fill("#text", "a");
  await page.keyboard.press("Shift+Enter");
  assert((await page.inputValue("#text")).includes("\n"), "Shift+Enter did not add a line");
  await page.keyboard.press("Enter");
  await page.waitForFunction(() => document.getElementById("text").value === "");
  assert((await calls(page, "send_text")) === 1, "Enter did not send");
});

test("phone: Enter starts a new line and does not send", PHONE, async ({ page }) => {
  await openChat(page);
  await page.fill("#text", "a");
  await page.focus("#text");
  await page.keyboard.press("Enter");
  assert((await page.inputValue("#text")) === "a\n", "Enter did not add a line");
  assert((await calls(page, "send_text")) === 0, "Enter sent the message");
});

// The QR scanner's own Cancel button must be visible and work (0.7.0 hid it).
test("phone: the QR scanner shows Cancel, and Cancel ends the scan", PHONE, async ({ page }) => {
  const done = page.evaluate(() => scanQr());
  const cancel = page.locator("#scan-ui button");
  await cancel.waitFor({ state: "visible" });
  await cancel.click();
  assert((await done) === null, "the scan did not end");
  assert((await page.locator("#scan-ui").count()) === 0, "the scanner stayed on screen");
  assert(!(await page.evaluate(() => document.documentElement.classList.contains("scanning"))), "the page stayed see-through");
});

test("phone: a long press opens the chat menu without selecting text", PHONE, async ({ page }) => {
  const box = await page.locator("#conv-list li").first().boundingBox();
  const at = { x: box.x + 40, y: box.y + box.height / 2 };
  const cdp = await page.context().newCDPSession(page);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchStart", touchPoints: [at] });
  await page.waitForTimeout(700);
  await cdp.send("Input.dispatchTouchEvent", { type: "touchEnd", touchPoints: [] });
  await page.locator("#modal .sheet").waitFor({ state: "visible" });
  assert((await page.evaluate(() => String(window.getSelection()))) === "", "text got selected");
});

// ─────────────────────────── accessibility ───────────────────────────

const visibleButtonsWithoutName = (page) => page.evaluate(() =>
  [...document.querySelectorAll("button")]
    .filter((b) => b.offsetParent !== null)
    .filter((b) => !(b.getAttribute("aria-label") || "").trim() && !b.textContent.trim())
    .map((b) => b.id || b.className || b.outerHTML.slice(0, 60)));

test("every visible button has a name a screen reader can read", DESKTOP, async ({ page }) => {
  await openChat(page);
  const missing = await visibleButtonsWithoutName(page);
  assert(missing.length === 0, "buttons without a name: " + missing.join(", "));
});

test("the dialog is announced, holds the focus, and gives it back", DESKTOP, async ({ page }) => {
  await page.focus("#settings-btn");
  await page.click("#add-contact-btn");
  const dlg = page.locator("#modal [role=dialog]");
  assert((await dlg.count()) === 1, "no role=dialog");
  assert((await dlg.getAttribute("aria-modal")) === "true", "not aria-modal");
  assert(await page.evaluate(() => document.getElementById("modal").contains(document.activeElement)), "focus did not move into the dialog");
  for (let i = 0; i < 12; i++) {
    await page.keyboard.press("Tab");
    assert(await page.evaluate(() => document.getElementById("modal").contains(document.activeElement)), "Tab left the dialog");
  }
  await page.keyboard.press("Escape");
  assert(await page.evaluate(() => document.activeElement && document.activeElement.id === "add-contact-btn"), "focus did not come back");
});

test("chats can be opened, and their menu shown, with the keyboard", DESKTOP, async ({ page }) => {
  const item = page.locator("#conv-list li").first();
  await item.focus();
  assert(await item.evaluate((n) => n === document.activeElement), "the chat cannot take the focus");
  await page.keyboard.press("Enter");
  await page.waitForSelector("#messages .msg");
  await item.focus();
  await page.keyboard.press("Shift+F10");
  await page.locator("#modal .sheet").waitFor({ state: "visible" });
});

test("new messages are announced", DESKTOP, async ({ page }) => {
  assert((await page.getAttribute("#messages", "aria-live")) === "polite", "#messages is not a live region");
});

test("keyboard focus is visible", DESKTOP, async ({ page }) => {
  await page.focus("#settings-btn");
  await page.keyboard.press("Shift+Tab");
  await page.keyboard.press("Tab");
  const outline = await page.evaluate(() => {
    const s = getComputedStyle(document.activeElement);
    return s.outlineStyle !== "none" && parseFloat(s.outlineWidth) > 0;
  });
  assert(outline, "no outline on the focused element");
});

test("phone: buttons are at least 44 px to tap", PHONE, async ({ page }) => {
  await openChat(page);
  const small = await page.evaluate(() =>
    [...document.querySelectorAll("#chat-view button, #sidebar button.icon")]
      .filter((b) => b.offsetParent !== null)
      .map((b) => [b.id || b.className, b.getBoundingClientRect()])
      .filter(([, r]) => r.width < 44 || r.height < 44)
      .map(([n, r]) => `${n} ${Math.round(r.width)}×${Math.round(r.height)}`));
  assert(small.length === 0, "too small: " + small.join(", "));
});

test("presence is said in words, not only by colour", DESKTOP, async ({ page }) => {
  const named = await page.evaluate(() =>
    [...document.querySelectorAll("#conv-list .dot")].every((d) => (d.getAttribute("aria-label") || d.title || "").trim()));
  assert(named, "a presence dot has no words");
});

// ───────────────────────────── chat view ─────────────────────────────

test("messages are grouped by day", DESKTOP, async ({ page }) => {
  await openChat(page);
  const seps = await page.$$eval("#messages .day-sep", (l) => l.map((x) => x.textContent.trim()));
  assert(seps.length === 3, "expected 3 day separators, got " + JSON.stringify(seps));
  assert(seps[1] === "Dün" && seps[2] === "Bugün", "wrong labels: " + JSON.stringify(seps));
});

test("a voice message has a player with a progress bar", DESKTOP, async ({ page }) => {
  await openChat(page);
  const player = page.locator("#messages .voice").first();
  assert((await player.locator("button[aria-label]").count()) === 1, "no labelled play button");
  assert((await player.locator("input[type=range]").count()) === 1, "no progress bar");
  assert((await player.locator(".voice-time").textContent()).includes("0:07"), "no duration");
});

test("phone: the settings tabs all fit on screen", PHONE, async ({ page }) => {
  await page.evaluate(() => openSettings("privacy"));
  const fits = await page.evaluate(() => {
    const nav = document.getElementById("set-links");
    return nav.scrollWidth <= nav.clientWidth + 1;
  });
  assert(fits, "the tab bar scrolls sideways");
});

// ───────────────────────────── archive ─────────────────────────────

const archiveRows = (page) => page.evaluate(() => document.querySelectorAll("#set-pane ul.archived li").length);
const askArchive = async (page, pw) => {
  await page.evaluate(() => openSettings("privacy"));
  assert((await archiveRows(page)) === 0, "archived chats are shown before the password");
  await page.click("#archive-open");
  await page.fill("#modal input[type=password]", pw);
  await page.click("#modal button.primary");
};

test("the archive opens only with the account password", DESKTOP, async ({ page }) => {
  await askArchive(page, "nope");
  await page.waitForFunction(() => document.querySelector("#modal .error").textContent.length > 0);
  assert((await archiveRows(page)) === 0, "a wrong password opened the archive");
  await page.fill("#modal input[type=password]", "pw");
  await page.click("#modal button.primary");
  await page.waitForSelector("#set-pane ul.archived li");
  // Unarchive one chat: it leaves the archive and comes back to the list.
  await page.click("#set-pane ul.archived li .unarchive");
  await page.waitForFunction(() => !document.querySelector("#set-pane ul.archived"));
  const listed = await page.evaluate(() => [...document.querySelectorAll("#conv-list li")].some((li) => li.textContent.includes("Mehmet")));
  assert(listed, "the unarchived chat is not back in the list");
  // Leaving and coming back asks for the password again.
  await page.evaluate(() => renderSettings("lock"));
  await page.evaluate(() => renderSettings("archive"));
  assert(!(await page.evaluate(() => state.archiveOpen)), "the archive stayed open after leaving it");
});

test("a group invitation from a stranger waits for Join or Decline", DESKTOP, async ({ page }) => {
  await page.evaluate(() => { window.__invite = true; return refreshSidebar(); });
  await page.waitForSelector("#requests .request");
  const text = await page.evaluate(() => document.querySelector("#requests .request").textContent);
  assert(text.includes("Kamp") && text.includes("PIP-EEEE-FFFF"), "the invitation card is incomplete: " + text);
  await page.click("#requests .request button.primary");
  await page.waitForFunction(() => !document.querySelector("#requests .request"));
  assert((await calls(page, "answer_group_invite")) === 1, "the answer was not sent");
  assert(await page.evaluate(() => state.groups.length === 1), "the group was not joined");
});

test("an archived chat opens from the archive", DESKTOP, async ({ page }) => {
  await askArchive(page, "pw");
  await page.waitForSelector("#set-pane ul.archived li");
  await page.click("#set-pane ul.archived li");
  await page.waitForFunction(() => !document.getElementById("main").classList.contains("hidden"));
  const title = await page.evaluate(() => document.getElementById("chat-name").textContent);
  assert(title.includes("Mehmet"), "the archived chat did not open: " + title);
});

test("the panic password opens an empty archive", DESKTOP, async ({ page }) => {
  await askArchive(page, "panic");
  await page.waitForFunction(() => document.getElementById("modal").classList.contains("hidden"));
  await page.waitForSelector("#set-pane .note");
  assert((await archiveRows(page)) === 0, "the archive still shows chats after the panic password");
});

// ───────────────────────────── design check ─────────────────────────────

// Empty parts of a dialog or a settings page must not show up as "null".
test("no stray \"null\" text in dialogs or settings", PHONE, async ({ page }) => {
  await page.click("#add-contact-btn");
  assert(!(await page.textContent("#modal-body")).includes("null"), "add contact shows null");
  await page.evaluate(() => closeModal());
  await page.evaluate(() => openSettings("lock"));
  assert(!(await page.textContent("#set-pane")).includes("null"), "lock settings show null");
});

// Phones: the keyboard opens only when a field is tapped.
test("phone: dialogs do not open the keyboard by themselves", PHONE, async ({ page }) => {
  const typing = () => page.evaluate(() => /INPUT|TEXTAREA/.test(document.activeElement.tagName));
  for (const id of ["#add-contact-btn", "#new-group-btn"]) {
    await page.click(id);
    assert(!(await typing()), `${id} opened the keyboard`);
    await page.evaluate(() => closeModal());
  }
  await page.evaluate(() => showBackup());
  assert(!(await typing()), "the backup dialog opened the keyboard");
});

// Long names and words stay on screen.
test("phone: nothing runs off the side of the screen", PHONE, async ({ page }) => {
  await openChat(page);
  const wide = await page.evaluate(() => document.documentElement.scrollWidth > innerWidth);
  assert(!wide, "the page scrolls sideways");
});

// iPhone: with the keyboard up, the field being typed into stays in the
// part of the screen the keyboard leaves free (it used to hide the
// nickname field of "Add contact").
test("phone: the keyboard never covers the field being typed into", PHONE, async ({ page }) => {
  const free = 407;
  const check = async (what) => {
    const n = await page.locator("#modal input:not([type=checkbox]), #modal textarea").count();
    for (let i = 0; i < n; i++) {
      const f = page.locator("#modal input:not([type=checkbox]), #modal textarea").nth(i);
      await page.evaluate((v) => { document.documentElement.style.setProperty("--vvh", v + "px"); document.documentElement.classList.add("kb"); }, free);
      await f.focus();
      await page.waitForTimeout(450);
      const [top, bottom] = await f.evaluate((e) => { const r = e.getBoundingClientRect(); return [r.top, r.bottom]; });
      assert(top >= 0 && bottom <= free, `${what}: field ${i} is under the keyboard (${Math.round(top)}–${Math.round(bottom)})`);
    }
    await page.evaluate(() => closeModal());
  };
  await page.click("#add-contact-btn");
  await check("add contact");
  await page.evaluate(() => showPanic());
  await check("panic password");
  await page.evaluate(() => showBackup());
  await check("backup");
});

// Adding someone sends them a request at once; it shows up with Accept and
// Decline even when they wrote nothing yet.
test("a contact request without messages can be accepted or declined", DESKTOP, async ({ page }) => {
  await page.evaluate(async () => { window.__request = true; await refreshSidebar(); });
  const card = page.locator(".request", { hasText: "PIP-RRRR-SSSS" });
  await card.waitFor();
  assert((await card.textContent()).includes("Seni kişilerine eklemek istiyor"), "the request does not say what happened");
  assert((await card.locator("button", { hasText: "Aç" }).count()) === 0, "an empty request offers to open a chat");
  await card.locator("button", { hasText: "Reddet" }).click();
  await page.waitForFunction(() => !document.body.textContent.includes("PIP-RRRR-SSSS"));
  const removed = await page.evaluate(() => window.__calls.some((c) => c[0] === "contact_action" && c[1].action === "remove"));
  assert(removed, "Decline did not remove the request");
});

// Apple asks for a way to report people: it blocks them and opens a
// report e-mail with only their token and the reason.
test("report blocks the contact and opens a report", DESKTOP, async ({ page }) => {
  await page.evaluate(async () => { window.__request = true; await refreshSidebar(); });
  const card = page.locator(".request", { hasText: "PIP-RRRR-SSSS" });
  await card.locator("button", { hasText: "Şikayet et" }).click();
  await page.locator("#modal select").selectOption("harassment");
  await page.locator("#modal button", { hasText: "Engelle ve şikayet et" }).click();
  await page.waitForFunction(() => window.__calls.some((c) => c[0] === "report_contact"));
  const calls = await page.evaluate(() => window.__calls.filter((c) => ["contact_action", "report_contact"].includes(c[0])).map((c) => [c[0], c[1].action || c[1].reason, c[1].tokenStr]));
  const i = calls.findIndex((c) => c[0] === "contact_action" && c[1] === "block" && c[2] === "PIP-RRRR-SSSS");
  const j = calls.findIndex((c) => c[0] === "report_contact" && c[1] === "harassment" && c[2] === "PIP-RRRR-SSSS");
  assert(i >= 0 && j > i, "report did not block first and then open the e-mail: " + JSON.stringify(calls));
});

test("About shows where to write for support", DESKTOP, async ({ page }) => {
  await page.evaluate(() => openSettings("about"));
  await page.locator(".about", { hasText: "Destek ve şikayet: destek@example.org" }).waitFor({ timeout: 5000 });
});

// ───────────────────────────── runner ─────────────────────────────

const only = process.argv[2];
const browser = await chromium.launch();
let failed = 0;
for (const t of tests) {
  if (only && !t.name.includes(only)) continue;
  const env = await open(browser, t.device);
  try {
    await t.fn(env);
    assert(env.errors.length === 0, "page errors: " + env.errors.join(" | "));
    console.log("ok    " + t.name);
  } catch (e) {
    failed++;
    console.log("FAIL  " + t.name + "\n      " + String(e.message).split("\n")[0]);
  } finally {
    await env.ctx.close();
  }
}
await browser.close();
console.log(failed ? `\n${failed} failed` : "\nall passed");
process.exit(failed ? 1 : 0);
