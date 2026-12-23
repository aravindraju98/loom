import { useEffect, useRef, useState } from "preact/hooks";
import { save } from "@tauri-apps/plugin-dialog";
import { api } from "../api";
import type { KvDiskInfo } from "../api";
import type { ChatHit, ChatSummary } from "../api";
import { ChatView } from "../ChatView";
import { Icon } from "../icons";
import { busy, chat, chatFilter, chatMarkdown, chats, errText, openChat, refreshChats, removeChat, renameChat, setChatKvCache, settings, showAllChats, startNewChat, toast } from "../state";
import { confirmDialog } from "../ui/Confirm";

function when(ts: number): string {
  const d = Date.now() - ts;
  if (d < 60_000) return "now";
  if (d < 3_600_000) return `${Math.floor(d / 60_000)}m`;
  if (d < 86_400_000) return `${Math.floor(d / 3_600_000)}h`;
  if (d < 7 * 86_400_000) return `${Math.floor(d / 86_400_000)}d`;
  return new Date(ts).toLocaleDateString([], { month: "short", day: "numeric" });
}

async function exportChat() {
  const c = chat.value;
  const name = (c.title || "chat").replace(/[\\/:*?"<>|]+/g, " ").trim().slice(0, 60) || "chat";
  try {
    const dest = await save({ defaultPath: `${name}.md`, filters: [{ name: "Markdown", extensions: ["md"] }] });
    if (!dest) return;
    await api.saveTextFile(dest, chatMarkdown(c));
    toast("Chat exported", "success");
  } catch (e) {
    toast(`Export failed: ${errText(e)}`, "error");
  }
}

/** A folder's name for the chat list ("" is the app's own store: chats made with no folder open). */
const folderLabel = (f: string | undefined) => (f ? f.replace(/[\\/]+$/, "").split(/[\\/]/).pop() || f : "No folder");

async function askDelete(id: string, title: string, folder?: string) {
  const ok = await confirmDialog({
    title: "Delete chat?",
    body: `"${title || "Untitled"}" and its restore points will be deleted. Files in your workspace are not affected.`,
    confirm: "Delete",
    danger: true,
  });
  if (ok) await removeChat(id, folder);
}

/** `text` with each word of `q` marked. */
function Highlight({ text, q }: { text: string; q: string }) {
  const words = q.split(/\s+/).filter(Boolean).map((w) => w.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  if (!words.length) return <>{text}</>;
  const parts = text.split(new RegExp(`(${words.join("|")})`, "gi"));
  return <>{parts.map((p, i) => (i % 2 ? <mark key={i}>{p}</mark> : p))}</>;
}

/** Past chats: search (titles, what was said, files changed), open, rename, delete. */
function ChatMenu({ onClose }: { onClose: () => void }) {
  const ref = useRef<HTMLDivElement>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [cursor, setCursor] = useState(0);
  const q = chatFilter.value.trim().toLowerCase();
  // titles match at once; what was said (and the files changed) is searched in the background
  const [hits, setHits] = useState<ChatHit[]>([]);
  useEffect(() => {
    if (q.length < 2) {
      setHits([]);
      return;
    }
    let alive = true;
    const t = setTimeout(() => void api.chatSearch(q, showAllChats.value).then((r) => alive && setHits(r)).catch(() => alive && setHits([])), 150);
    return () => {
      alive = false;
      clearTimeout(t);
    };
  }, [q, showAllChats.value]);
  const byTitle = q ? chats.value.filter((c) => (c.title ?? "").toLowerCase().includes(q)) : chats.value;
  const snippets = new Map(hits.map((h) => [h.id, h.snippet]));
  const list: (ChatSummary & { snippet?: string })[] = q
    ? [
      ...byTitle.map((c) => ({ ...c, snippet: snippets.get(c.id) })),
      ...hits.filter((h) => !byTitle.some((c) => c.id === h.id)).map((h) => ({ id: h.id, title: h.title, updated: h.updated, snippet: h.snippet, folder: h.folder })),
    ]
    : chats.value;

  useEffect(() => {
    ref.current?.querySelector<HTMLInputElement>("input")?.focus();
    const off = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && !(e.target as HTMLElement).closest(".chat-title-btn") && onClose();
    window.addEventListener("mousedown", off);
    return () => window.removeEventListener("mousedown", off);
  }, []);

  const pick = (c: ChatSummary) => {
    onClose();
    void openChat(c.id, c.folder);
  };
  const here = settings.value?.workspace ?? "";
  const toggleAll = () => {
    showAllChats.value = !showAllChats.value;
    void refreshChats();
  };

  return (
    <div class="chat-menu" ref={ref} role="dialog" aria-label="Chats">
      <div class="searchbar">
        <Icon name="search" size={13} />
        <input
          placeholder="Search chats: titles, messages, file names"
          aria-label="Search chats"
          value={chatFilter.value}
          onInput={(e) => { chatFilter.value = (e.target as HTMLInputElement).value; setCursor(0); }}
          onKeyDown={(e) => {
            if (e.key === "Escape") onClose();
            else if (e.key === "ArrowDown") { e.preventDefault(); setCursor(Math.min(cursor + 1, list.length - 1)); }
            else if (e.key === "ArrowUp") { e.preventDefault(); setCursor(Math.max(cursor - 1, 0)); }
            else if (e.key === "Enter" && list[cursor]) pick(list[cursor]);
          }}
        />
      </div>
      <label class="chat-menu-scope hint small" title="Chats are kept with their folder, in .harness\\chats">
        <input type="checkbox" checked={showAllChats.value} onChange={toggleAll} />
        Show chats from all folders
        {!showAllChats.value && here && <span class="grow ellipsis"> · {folderLabel(here)}</span>}
      </label>
      <div class="chat-menu-list" role="listbox" aria-label="Chat history">
        {chats.value.length === 0 && <div class="menu-empty">{showAllChats.value ? "No chats yet." : "No chats in this folder yet."}</div>}
        {chats.value.length > 0 && list.length === 0 && <div class="menu-empty">No chats match.</div>}
        {list.map((c, i) => {
          const sel = c.id === chat.value.id;
          return (
            <div key={c.id} class={`chat-row ${sel ? "sel" : ""} ${i === cursor ? "cursor" : ""}`} role="option" aria-selected={sel}>
              {renaming === c.id ? (
                <input
                  class="chatitem-edit"
                  aria-label="Chat title"
                  value={c.title ?? ""}
                  ref={(el) => el?.focus()}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") { void renameChat(c.id, (e.target as HTMLInputElement).value, c.folder); setRenaming(null); }
                    if (e.key === "Escape") setRenaming(null);
                  }}
                  onBlur={(e) => { void renameChat(c.id, (e.target as HTMLInputElement).value, c.folder); setRenaming(null); }}
                />
              ) : (
                <button class="chat-row-open" onClick={() => pick(c)} onMouseEnter={() => setCursor(i)}>
                  <span class="chat-row-main grow">
                    <span class="ellipsis">{c.title || "Untitled"}</span>
                    {showAllChats.value && !(c.folder && here && c.folder.toLowerCase() === here.replace(/[\\/]+$/, "").toLowerCase()) && (
                      <span class="chat-row-folder ellipsis" title={c.folder || "Made with no folder open"}><Icon name="folder" size={10} /> {folderLabel(c.folder)}</span>
                    )}
                    {c.snippet && <span class="chat-row-snippet ellipsis"><Highlight text={c.snippet} q={q} /></span>}
                  </span>
                  <span class="chat-row-when">{when(c.updated)}</span>
                </button>
              )}
              <button class="icon-btn sm" title="Rename" aria-label={`Rename ${c.title || "chat"}`} onClick={() => setRenaming(c.id)}>
                <Icon name="pencil" size={12} />
              </button>
              <button class="icon-btn sm danger" title="Delete" aria-label={`Delete ${c.title || "chat"}`} onClick={() => void askDelete(c.id, c.title ?? "", c.folder)}>
                <Icon name="trash" size={12} />
              </button>
            </div>
          );
        })}
      </div>
    </div>
  );
}

/**
 * This chat's prompt cache on disk, from the chat header: follow Settings, always save this chat, or never. The icon is lit
 * when this chat is saved, so it is clear at a glance. Turning it off deletes what was saved of the chat.
 */
function CacheMenu() {
  const [open, setOpen] = useState(false);
  const [info, setInfo] = useState<KvDiskInfo | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const own = chat.value.kv_cache;
  useEffect(() => {
    void api.kvDiskInfo().then(setInfo).catch(() => setInfo(null));
  }, [open, own]);
  useEffect(() => {
    if (!open) return;
    const off = (e: MouseEvent) => !ref.current?.contains(e.target as Node) && setOpen(false);
    const esc = (e: KeyboardEvent) => e.key === "Escape" && setOpen(false);
    window.addEventListener("mousedown", off);
    window.addEventListener("keydown", esc);
    return () => {
      window.removeEventListener("mousedown", off);
      window.removeEventListener("keydown", esc);
    };
  }, [open]);
  const follow = info?.decision.on ?? false;
  const saved = own ? own === "on" : follow;
  const pick = (m: "follow" | "on" | "off") => {
    setOpen(false);
    void setChatKvCache(m);
    if (m === "off") toast("This chat's saved prompt cache was deleted, and it won't be saved.", "info");
  };
  const choices: { id: "follow" | "on" | "off"; label: string; hint: string }[] = [
    { id: "follow", label: "Follow Settings", hint: `Settings → Server says ${follow ? "save" : "don't save"}${info?.drive === "ssd" ? " (this folder is on an SSD)" : info?.drive === "hdd" ? " (this folder is on a hard disk)" : ""}` },
    { id: "on", label: "Save this chat", hint: "So it opens fast after a restart. Uses disk space and disk writes." },
    { id: "off", label: "Never save this chat", hint: "Nothing of it is written, and what was saved is deleted." },
  ];
  const current = own ?? "follow";
  return (
    <div class="cache-menu-wrap" ref={ref}>
      <button
        class={`icon-btn sm ${saved ? "on" : ""}`}
        title={`Prompt cache for this chat: ${saved ? "saved" : "not saved"}${own ? "" : " (follows Settings)"}`}
        aria-label="Prompt cache for this chat"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        <Icon name="zap" size={14} />
      </button>
      {open && (
        <div class="ctx-menu cache-menu" role="menu" aria-label="Prompt cache for this chat">
          <div class="menu-title">Prompt cache on disk</div>
          {choices.map((c) => (
            <button key={c.id} role="menuitemradio" aria-checked={current === c.id} class={`menu-item ${current === c.id ? "sel" : ""}`} onClick={() => pick(c.id)}>
              <span class="grow">
                <span class="menu-name">{c.label}</span>
                <span class="menu-sub">{c.hint}</span>
              </span>
              {current === c.id && <Icon name="check" size={13} />}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

export function ChatPanel() {
  const [menu, setMenu] = useState(false);
  const title = chat.value.messages.length ? chat.value.title : "New chat";
  return (
    <section class="chat-panel" aria-label="Chat">
      <div class="pane-head chat-head">
        <button class="chat-title-btn" aria-expanded={menu} aria-haspopup="dialog" disabled={busy.value} title="Switch chat" onClick={() => setMenu(!menu)}>
          <span class="ellipsis">{title}</span>
          <Icon name="chevron" size={12} />
        </button>
        <span class="spacer" />
        <CacheMenu />
        {chat.value.messages.length > 0 && (
          <button class="icon-btn sm" title="Export as Markdown" aria-label="Export chat as Markdown" onClick={() => void exportChat()}>
            <Icon name="save" size={14} />
          </button>
        )}
        <button class="icon-btn sm" title="New chat" aria-label="New chat" disabled={busy.value} onClick={startNewChat}>
          <Icon name="plus" size={15} />
        </button>
        {menu && <ChatMenu onClose={() => setMenu(false)} />}
      </div>
      <ChatView />
    </section>
  );
}
