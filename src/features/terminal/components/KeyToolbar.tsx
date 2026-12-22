import { useEffect, useState } from "react";
import { ArrowDown, ArrowLeft, ArrowLeftToLine, ArrowRight, ArrowRightToLine, ArrowUp, Delete, Keyboard } from "lucide-react";
import { applyModifiers, ctrlChar, CTRL_SHORTCUTS, NO_MODIFIERS, specialKeySequence, type Modifiers, type SpecialKey } from "../keys";
import { getTerminal, sendToSession, setModifiers } from "../services/terminalRegistry";
import { getSession, useSessions } from "@/features/sessions/store";
import { RepeatKey } from "./RepeatKey";

type Mod = keyof Modifiers;

const SYMBOLS = ["|", "~", "/", "\\", "-", "_", "$", "`", ";", ":", "*", "&", ">", "<", "'", '"'];

/**
 * Two fixed rows above the Android soft keyboard. Pointer presses preserve
 * terminal focus; click handlers also support keyboard and assistive input.
 */
export function KeyToolbar({ sessionKey, disabled, expanded = false }: { sessionKey: string; disabled: boolean; expanded?: boolean }) {
  const [mods, setMods] = useState<Modifiers>(NO_MODIFIERS);

  // Sticky modifiers also apply to the next character typed on the keyboard.
  useEffect(() => {
    setModifiers(sessionKey, mods, () => setMods(NO_MODIFIERS));
    return () => setModifiers(sessionKey, NO_MODIFIERS, null);
  }, [sessionKey, mods]);

  const appCursor = () => getTerminal(sessionKey)?.term.modes.applicationCursorKeysMode ?? false;

  const send = (data: string) => {
    if (disabled) return;
    sendToSession(sessionKey, data);
    setMods(NO_MODIFIERS);
  };
  const special = (k: SpecialKey) => send(specialKeySequence(k, mods, appCursor()));
  const arrow = (direction: "left" | "right") => {
    if (useSessions.getState().activeKey !== sessionKey || getSession(sessionKey)?.state !== "connected") return;
    special(direction);
    return getTerminal(sessionKey)?.writeChain;
  };
  const symbol = (s: string) => send(applyModifiers(s, mods));
  const toggle = (m: Mod) => setMods((cur) => ({ ...cur, [m]: !cur[m] }));

  const toggleKeyboard = () => {
    const ta = getTerminal(sessionKey)?.term.textarea;
    if (!ta) return;
    if (document.activeElement === ta) ta.blur();
    else ta.focus();
  };

  return (
    <div className="terminal-keyboard" role="group" aria-label="Terminal keys">
      <div className="terminal-keyboard-grid">
        <Key label="ESC" disabled={disabled} onPress={() => special("esc")} />
        <Key label="|" title="Pipe" disabled={disabled} onPress={() => symbol("|")} />
        <Key label="/" title="Slash" disabled={disabled} onPress={() => symbol("/")} />
        <Key label="HOME" disabled={disabled} onPress={() => special("home")} />
        <Key label={<ArrowUp size={20} />} title="Up" disabled={disabled} onPress={() => special("up")} />
        <Key label="END" disabled={disabled} onPress={() => special("end")} />
        <Key label="PGUP" title="Page up" disabled={disabled} onPress={() => special("pageUp")} />
        <Key label={<Delete size={22} className="rotate-180" />} title="Delete" disabled={disabled} onPress={() => special("delete")} />

        <Key label={<ArrowRightToLine size={21} />} title="Tab — shell completion" disabled={disabled} onPress={() => special("tab")} />
        <Key label="CTRL" active={mods.ctrl} disabled={disabled} onPress={() => toggle("ctrl")} />
        <Key label="ALT" active={mods.alt} disabled={disabled} onPress={() => toggle("alt")} />
        <RepeatKey title="Left" disabled={disabled} onPress={() => arrow("left")}><ArrowLeft size={20} /></RepeatKey>
        <Key label={<ArrowDown size={20} />} title="Down" disabled={disabled} onPress={() => special("down")} />
        <RepeatKey title="Right" disabled={disabled} onPress={() => arrow("right")}><ArrowRight size={20} /></RepeatKey>
        <Key label="PGDN" title="Page down" disabled={disabled} onPress={() => special("pageDown")} />
        <Key label={<Delete size={22} />} title="Backspace" disabled={disabled} onPress={() => special("backspace")} />
      </div>
      {expanded && (
        <div className="terminal-keyboard-extras" role="group" aria-label="Extra terminal keys">
          <Row>
            <Key label="SHIFT" active={mods.shift} disabled={disabled} onPress={() => toggle("shift")} />
            <Key label="INS" title="Insert" disabled={disabled} onPress={() => special("insert")} />
            <Key label={<ArrowLeftToLine size={20} />} title="Shift+Tab" disabled={disabled} onPress={() => send(specialKeySequence("tab", { ...mods, shift: true }))} />
            <Key label={<Keyboard size={20} />} title="Show or hide keyboard" onPress={toggleKeyboard} />
            {CTRL_SHORTCUTS.map((c) => (
              <Key key={c} label={`^${c.toUpperCase()}`} title={`Ctrl+${c.toUpperCase()}`} disabled={disabled} onPress={() => send(ctrlChar(c) ?? "")} />
            ))}
          </Row>
          <Row>
            {SYMBOLS.map((s) => (
              <Key key={s} label={s} disabled={disabled} onPress={() => symbol(s)} />
            ))}
          </Row>
        </div>
      )}
    </div>
  );
}

function Row({ children }: { children: React.ReactNode }) {
  return <div className="terminal-keyboard-extra-row no-scrollbar">{children}</div>;
}

function Key(props: {
  label: React.ReactNode;
  onPress: () => void;
  title?: string;
  active?: boolean;
  disabled?: boolean;
}) {
  const { label, onPress, title, active, disabled } = props;
  return (
    <button
      type="button"
      title={title}
      aria-label={title ?? (typeof label === "string" ? label : undefined)}
      aria-pressed={active}
      disabled={disabled}
      onPointerDown={(e) => {
        e.preventDefault();
      }}
      onClick={onPress}
      className={`terminal-key ${active ? "terminal-key-active" : ""}`}
    >
      {label}
    </button>
  );
}
