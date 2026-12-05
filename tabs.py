import tkinter as tk
from tkinter import messagebox
from widgets import *
from engines import ResolutionEngine, ProfileEngine

# ── Profile Dialog (standalone Toplevel — no Modal inheritance) ────────
class ProfileDialog(tk.Toplevel):
    """
    Standalone dialog — does NOT inherit Modal.
    All StringVars must be created AFTER super().__init__() completes.
    """
    def __init__(self, parent, displays, monitors=None, profile=None):
        # 1. Init Toplevel FIRST before any StringVar / tk variable
        top = parent if isinstance(parent, (tk.Tk, tk.Toplevel)) else parent.winfo_toplevel()
        super().__init__(top)
        self.title("Edit Profile" if profile else "New Profile")
        self.configure(bg=BG)
        self.resizable(False, False)
        self.transient(top)
        self.result = None

        # 2. Now safe to create StringVars — use _var_ prefix to avoid shadowing tkinter internals
        self._displays = displays
        self._monitors = monitors or []
        self._profile  = profile
        self._var_name = tk.StringVar(master=self, value=profile["name"] if profile else "")
        self._display_labels = {}
        self._display_by_label = {}
        for index, display in enumerate(displays):
            target = display.get("target_id") or display.get("name") or f"display-{index}"
            base = display.get("string") or target
            # Include the explicit live target whenever labels repeat. This
            # keeps profile edits deterministic on systems with two identical
            # adapters or panels.
            label = f"{base} · {target}"
            self._display_labels[target] = label
            self._display_by_label[label] = display
        profile_target = (profile or {}).get("monitor_device")
        profile_adapter = (profile or {}).get("monitor_adapter_id")
        selected = self._display_labels.get(profile_target)
        if selected and profile_adapter:
            chosen = self._display_by_label[selected]
            if chosen.get("adapter_id") != profile_adapter:
                selected = None
        if selected is None and profile:
            # Only legacy profiles without an explicit target may use the
            # human label as a hint, and only when that hint is unique.
            if not profile_target:
                matches = [label for label, display in self._display_by_label.items()
                           if display.get("string") == profile.get("monitor_name")]
                selected = matches[0] if len(matches) == 1 else ""
        initial_target = selected if profile else (selected or
                         (next(iter(self._display_by_label), "") if displays else ""))
        self._var_mon  = tk.StringVar(master=self, value=initial_target or "")
        self._var_w    = tk.StringVar(master=self, value=str(profile["width"])   if profile else "1920")
        self._var_h    = tk.StringVar(master=self, value=str(profile["height"])  if profile else "1080")
        self._var_hz   = tk.StringVar(master=self, value=str(profile["frequency"]) if profile else "60")
        self._var_bpp  = tk.StringVar(master=self, value=str(profile.get("bpp",32)) if profile else "32")
        # StringVar per monitor: 'none' | 'enable' | 'disable'
        existing_actions = (profile.get("monitor_actions", {}) if profile else {})
        # backward-compat: old profiles used disable_monitors list
        old_disabled = set(profile.get("disable_monitors", [])) if profile else set()
        self._var_action = {}
        for m in self._monitors:
            iid     = m["instance_id"]
            default = existing_actions.get(iid,
                        "disable" if iid in old_disabled else "none")
            self._var_action[iid] = tk.StringVar(master=self, value=default)

        # 3. Build UI
        self._build()

        # 4. Size & center
        width  = 540
        height = 560 + max(0, len(self._monitors)) * 42
        height = min(height, self.winfo_screenheight() - 80)
        sw, sh = self.winfo_screenwidth(), self.winfo_screenheight()
        self.geometry(f"{width}x{height}+{(sw-width)//2}+{(sh-height)//2}")
        self.grab_set()
        self.focus_set()

    def _lbl(self, parent, text, fg=MUTED):
        tk.Label(parent, text=text, font=(FONT,8,"bold"), fg=fg, bg=BG).pack(anchor=tk.W)

    def _entry(self, parent, var, width=None):
        kw = {"width": width} if width else {}
        e = tk.Entry(parent, textvariable=var, font=(MONO,10), fg=TEXT, bg=CARD2,
                     insertbackground=CYAN, relief=tk.FLAT, bd=0, **kw)
        e.pack(fill=tk.X if not width else tk.NONE, pady=(2,8), ipady=6)
        return e

    def _build(self):
        # Header
        tk.Label(self, text="  Resolution Profile",
                 font=(FONT,13,"bold"), fg=CYAN, bg=BG).pack(pady=(20,4))
        tk.Frame(self, bg=BORDER, height=1).pack(fill=tk.X, padx=20, pady=(0,16))

        body = tk.Frame(self, bg=BG)
        body.pack(fill=tk.X, padx=24)

        # Profile name
        self._lbl(body, "PROFILE NAME")
        self._entry(body, self._var_name)

        # Monitor
        self._lbl(body, "MONITOR")
        choices = list(self._display_by_label) if self._displays else ["No displays found"]
        om = tk.OptionMenu(body, self._var_mon, *choices)
        om.config(font=(FONT,9), fg=TEXT, bg=CARD2, activebackground=HOVER,
                  activeforeground=TEXT, relief=tk.FLAT, bd=0, highlightthickness=0)
        om["menu"].config(bg=CARD2, fg=TEXT, activebackground=ACCENT, font=(FONT,9))
        om.pack(fill=tk.X, pady=(2,12))

        # Resolution fields in a row
        self._lbl(body, "RESOLUTION  —  free-type any value")
        row = tk.Frame(body, bg=BG); row.pack(fill=tk.X)
        for var, w, label in [(self._var_w,7,"W"), (self._var_h,7,"H"),
                               (self._var_hz,5,"Hz"), (self._var_bpp,4,"BPP")]:
            col = tk.Frame(row, bg=BG); col.pack(side=tk.LEFT, padx=(0,10))
            tk.Label(col, text=label, font=(FONT,7,"bold"), fg=DIM, bg=BG).pack(anchor=tk.W)
            e = tk.Entry(col, textvariable=var, font=(MONO,11,"bold"),
                         fg=CYAN, bg=CARD2, insertbackground=CYAN,
                         relief=tk.FLAT, bd=0, width=w)
            e.pack(ipady=7, pady=(2,0))
        # Note about custom resolution
        note_f = tk.Frame(body, bg=NOTE_BG, highlightbackground=NOTE_BORDER, highlightthickness=1)
        note_f.pack(fill=tk.X, pady=(10,4))
        tk.Label(note_f,
                 text="\u26a0  Custom resolutions (e.g. 2088x1440) must first be added\n"
                      "   via NVIDIA Control Panel > Change Resolution > Customize,\n"
                      "   or using Custom Resolution Utility (CRU).",
                 font=(FONT,7), fg=NOTE_FG, bg=NOTE_BG,
                 justify=tk.LEFT, padx=8, pady=6).pack(anchor=tk.W)

        # ── Monitor actions on Apply ──
        if self._monitors:
            tk.Frame(body, bg=BORDER, height=1).pack(fill=tk.X, pady=(12,6))
            self._lbl(body, "MONITOR ACTIONS WHEN PROFILE IS APPLIED")
            # Column headers
            hdr = tk.Frame(body, bg=BG); hdr.pack(fill=tk.X, pady=(2,4))
            tk.Label(hdr, text="MONITOR", font=(FONT,7,"bold"), fg=DIM, bg=BG, width=26, anchor=tk.W).pack(side=tk.LEFT)
            for lbl in ["NO CHANGE", "ENABLE", "DISABLE"]:
                tk.Label(hdr, text=lbl, font=(FONT,7,"bold"), fg=DIM, bg=BG, width=9, anchor=tk.CENTER).pack(side=tk.LEFT)
            for m in self._monitors:
                iid      = m["instance_id"]
                avar     = self._var_action[iid]
                is_on    = m.get("enabled", True)
                status_t = "\u25cf" if is_on else "\u25cb"
                status_c = GREEN if is_on else MUTED

                row2 = tk.Frame(body, bg=CARD, highlightbackground=BORDER,
                                highlightthickness=1)
                row2.pack(fill=tk.X, pady=2)

                # Monitor name + status
                info = tk.Frame(row2, bg=CARD); info.pack(side=tk.LEFT, padx=8, pady=6, fill=tk.X, expand=True)
                tk.Label(info, text=status_t, font=(FONT,8,"bold"), fg=status_c, bg=CARD).pack(side=tk.LEFT)
                tk.Label(info, text=f"  {m['name']}", font=(FONT,8), fg=TEXT, bg=CARD).pack(side=tk.LEFT)

                # Segmented radio: None / Enable / Disable
                seg = tk.Frame(row2, bg=CARD); seg.pack(side=tk.RIGHT, padx=6, pady=4)
                radio_opts = [
                    ("none",    "—",         MUTED,  CARD2),
                    ("enable",  "\u2713 ON",    GREEN,  TINT_GREEN),
                    ("disable", "\u2715 OFF",   RED,    TINT_RED),
                ]
                for val, txt, fg_col, sel_bg in radio_opts:
                    def _make_rb(v=val, fg=fg_col, sbg=sel_bg):
                        rb = tk.Radiobutton(
                            seg, text=txt, variable=avar, value=v,
                            font=(FONT,8,"bold"), fg=fg, bg=CARD2,
                            activeforeground=fg, activebackground=HOVER,
                            selectcolor=sbg, indicatoron=False,
                            relief=tk.FLAT, bd=0, padx=8, pady=4,
                            cursor="hand2"
                        )
                        rb.pack(side=tk.LEFT, padx=2)
                    _make_rb()

        # Footer
        tk.Frame(self, bg=BORDER, height=1).pack(fill=tk.X, padx=20, pady=(16,12))
        foot = tk.Frame(self, bg=BG); foot.pack(fill=tk.X, padx=24, pady=(0,16))
        save = tk.Button(foot, text="SAVE", command=self._save,
                         font=(FONT,9,"bold"), fg=BG, bg=CYAN,
                         activeforeground=BG, activebackground=ACCENT,
                         relief=tk.FLAT, bd=0, padx=24, pady=8, cursor="hand2")
        save.pack(side=tk.RIGHT)
        cancel = tk.Button(foot, text="CANCEL", command=self.destroy,
                           font=(FONT,9,"bold"), fg=MUTED, bg=CARD2,
                           activeforeground=TEXT, activebackground=HOVER,
                           relief=tk.FLAT, bd=0, padx=16, pady=8, cursor="hand2")
        cancel.pack(side=tk.RIGHT, padx=(0,8))

    def _save(self):
        name = self._var_name.get().strip()
        if not name:
            messagebox.showwarning("Missing", "Please enter a profile name.", parent=self)
            return
        try:
            w   = int(self._var_w.get())
            h   = int(self._var_h.get())
            hz  = int(self._var_hz.get())
            bpp = int(self._var_bpp.get())
        except ValueError:
            messagebox.showerror("Invalid", "Width / Height / Hz / BPP must be integers.", parent=self)
            return
        selected_display = self._display_by_label.get(self._var_mon.get())
        if selected_display is None:
            messagebox.showerror("Display changed",
                                 "The selected display is no longer available. Refresh and choose it again.",
                                 parent=self)
            return
        mon_name = selected_display.get("string", "")
        mon_device = selected_display.get("target_id") or selected_display.get("name")
        # Collect monitor actions (skip 'none')
        actions = {iid: avar.get() for iid, avar in self._var_action.items()
                   if avar.get() != "none"}
        self.result = {
            "name": name, "monitor_name": mon_name, "monitor_device": mon_device,
            "monitor_adapter_id": selected_display.get("adapter_id", ""),
            "width": w, "height": h, "frequency": hz, "bpp": bpp,
            "monitor_actions": actions,
            "monitor_target_id": mon_device,
            # keep disable_monitors for backward compat
            "disable_monitors": [iid for iid, a in actions.items() if a == "disable"]
        }
        self.destroy()


# ── Resolution Tab ────────────────────────────────────────────────────
class ResolutionTab(tk.Frame):
    def __init__(self, parent, toast):
        super().__init__(parent, bg=BG)
        self._toast   = toast
        self._displays = []
        self._modes    = []
        self._sel_display = tk.StringVar()  # display target id, never a label
        self._filter   = tk.StringVar()
        self._sel_mode = None
        self._has_loaded_displays = False
        self._build()
        self.after(100, self._load_displays)

    def _build(self):
        # Top bar
        top = tk.Frame(self, bg=BG); top.pack(fill=tk.X, padx=20, pady=(16,0))
        section_label(top,"MONITOR").pack(side=tk.LEFT)
        self._mon_menu = tk.OptionMenu(top, self._sel_display, "Loading...")
        self._mon_menu.config(font=(FONT,9),fg=TEXT,bg=CARD2,activebackground=HOVER,
                               activeforeground=TEXT,relief=tk.FLAT,bd=0,highlightthickness=0)
        self._mon_menu["menu"].config(bg=CARD2,fg=TEXT,activebackground=ACCENT,font=(FONT,9))
        self._mon_menu.pack(side=tk.LEFT, padx=10)
        self._sel_display.trace_add("write", lambda *_: self._load_modes())

        btn(top,"↺ Refresh", self._load_displays, fg=MUTED, bg=CARD2).pack(side=tk.RIGHT)

        # Current resolution badge
        self._cur_lbl = tk.Label(self, text="Current: —", font=(MONO,10,"bold"),
                                  fg=CYAN, bg=BG); self._cur_lbl.pack(padx=20, anchor=tk.W)
        sep(self).pack(fill=tk.X, padx=20, pady=8)

        # Search
        sf = tk.Frame(self, bg=BG); sf.pack(fill=tk.X, padx=20, pady=(0,8))
        section_label(sf,"SEARCH").pack(side=tk.LEFT)
        self._filter.trace_add("write", lambda *_: self._filter_modes())
        tk.Entry(sf, textvariable=self._filter, font=(FONT,9), fg=TEXT, bg=CARD2,
                 insertbackground=CYAN, relief=tk.FLAT, bd=0, width=24).pack(
                     side=tk.LEFT, padx=8, ipady=5)

        # Mode list
        self._list_frame = ScrollFrame(self, bg=BG)
        self._list_frame.pack(fill=tk.BOTH, expand=True, padx=20)

        # Apply button
        sep(self).pack(fill=tk.X, padx=20, pady=8)
        self._apply_btn = btn(self,"▶  APPLY RESOLUTION", self._apply,
                               fg=BG, bg=CYAN, bold=True, pad_x=20, pad_y=12, font_size=10)
        self._apply_btn.pack(padx=20, pady=(0,16))

    def _load_displays(self):
        previous_target = self._sel_display.get()
        self._displays = ResolutionEngine.get_displays()
        menu = self._mon_menu["menu"]; menu.delete(0,"end")
        for d in self._displays:
            target = d.get("target_id") or d.get("name")
            lbl = ("★ " if d["primary"] else "") + f"{d['string']} · {target}"
            menu.add_command(label=lbl, command=lambda v=target: self._sel_display.set(v))
        targets = [(d.get("target_id") or d.get("name")) for d in self._displays]
        if previous_target in targets:
            self._sel_display.set(previous_target)
        elif not self._has_loaded_displays and targets:
            self._sel_display.set(next((t for d, t in zip(self._displays, targets) if d.get("primary")), targets[0]))
        else:
            self._sel_display.set("")
        self._has_loaded_displays = True
        self._load_modes()

    def _get_device(self):
        sel = self._sel_display.get()
        return next((d.get("target_id") or d.get("name") for d in self._displays
                     if (d.get("target_id") or d.get("name")) == sel), None)

    def _load_modes(self):
        dev = self._get_device()
        self._sel_mode = None
        self._sel_data = None
        if not dev:
            self._cur_lbl.config(text="Current: select a display")
            self._modes = []
            self._render_modes([])
            return
        self._modes = ResolutionEngine.get_modes(dev)
        cur = ResolutionEngine.get_current(dev)
        if cur:
            self._cur_lbl.config(
                text=f"Current: {cur['width']}×{cur['height']} @ {cur['frequency']}Hz  {cur['bpp']}bpp")
        self._render_modes(self._modes)

    def _filter_modes(self):
        q = self._filter.get().lower()
        filtered = [m for m in self._modes
                    if q in f"{m['width']}x{m['height']} {m['frequency']}"] if q else self._modes
        self._render_modes(filtered)

    def _render_modes(self, modes):
        for w in self._list_frame.inner.winfo_children(): w.destroy()
        self._sel_mode = None; self._sel_data = None; self._rows = []
        self._apply_btn.config(state=tk.DISABLED)
        for m in modes:
            text = f"  {m['width']} × {m['height']}  @  {m['frequency']} Hz    {m['bpp']}bpp"
            row = tk.Frame(self._list_frame.inner, bg=CARD, cursor="hand2",
                           highlightbackground=BORDER, highlightthickness=1)
            row.pack(fill=tk.X, pady=3)
            lbl = tk.Label(row, text=text, font=(MONO,9), fg=TEXT, bg=CARD,
                           anchor=tk.W, padx=12, pady=8)
            lbl.pack(fill=tk.X)
            row.bind("<Button-1>", lambda e, r=row, md=m: self._select(r, md))
            lbl.bind("<Button-1>", lambda e, r=row, md=m: self._select(r, md))
            row.bind("<Enter>", lambda e, r=row: r.config(bg=HOVER) if r!=self._sel_mode else None)
            row.bind("<Leave>", lambda e, r=row: r.config(bg=CARD) if r!=self._sel_mode else None)
            self._list_frame.bind_child_scroll(row)
            self._list_frame.bind_child_scroll(lbl)
            self._rows.append((row, m))

    def _select(self, row, mode):
        if self._sel_mode:
            recolor(self._sel_mode, CARD, BORDER)
        recolor(row, CARD2, CYAN)
        self._sel_mode = row; self._sel_data = mode
        self._apply_btn.config(state=tk.NORMAL)

    def _apply(self):
        if not hasattr(self,"_sel_data") or self._sel_data is None:
            self._toast.show("Select a resolution first", RED); return
        dev = self._get_device()
        if not dev or self._sel_data not in self._modes:
            self._sel_data = None
            self._toast.show("The selected display mode is stale; choose it again", ORANGE)
            return
        m = self._sel_data
        ok, msg = ResolutionEngine.apply_mode(dev, m["width"], m["height"], m["frequency"], m["bpp"])
        self._toast.show(msg, GREEN if ok else RED)
        if ok: self._load_modes()


# ── Profiles Tab ──────────────────────────────────────────────────────
class ProfilesTab(tk.Frame):
    def __init__(self, parent, toast, displays):
        super().__init__(parent, bg=BG)
        self._toast    = toast
        self._displays = displays
        self._monitors = None    # None = not yet fetched (lazy)
        self._selected = None
        self._build()
        self._load()

    def _ensure_monitors(self):
        """Fetch monitors on-demand and cache — no startup delay."""
        if self._monitors is None:
            from engines import MonitorEngine
            monitors, _ = MonitorEngine.get_monitors()
            self._monitors = monitors or []

    def _build(self):
        # Toolbar
        tb = tk.Frame(self, bg=BG); tb.pack(fill=tk.X, padx=20, pady=(16,0))
        tk.Label(tb, text="⊞  RESOLUTION PROFILES", font=(FONT,12,"bold"),
                 fg=CYAN, bg=BG).pack(side=tk.LEFT)
        for txt, cmd, color in [("✕ DELETE",self._delete,RED),
                                  ("✎ EDIT",self._edit,ORANGE),
                                  ("＋ ADD",self._add,GREEN),
                                  ("▶ APPLY",self._apply,CYAN)]:
            btn(tb,txt,cmd,fg=BG if color==CYAN else TEXT,bg=color,bold=color==CYAN).pack(
                side=tk.RIGHT, padx=3)
        sep(self).pack(fill=tk.X, padx=20, pady=(0,8))

        self._sf = ScrollFrame(self, bg=BG)
        self._sf.pack(fill=tk.BOTH, expand=True, padx=20, pady=(0,16))

    def _load(self):
        for w in self._sf.inner.winfo_children(): w.destroy()
        self._selected = None; self._cards = []
        profiles = ProfileEngine.load()
        if ProfileEngine.last_error:
            tk.Label(self._sf.inner, text=ProfileEngine.last_error,
                     font=(FONT,9), fg=RED, bg=BG, wraplength=640,
                     justify=tk.LEFT).pack(anchor=tk.W, pady=(18, 6))
        if not profiles:
            tk.Label(self._sf.inner, text="No profiles yet. Click ＋ ADD to create one.",
                     font=(FONT,10), fg=MUTED, bg=BG).pack(pady=40)
            return
        for p in profiles:
            card = tk.Frame(self._sf.inner, bg=CARD, highlightbackground=BORDER,
                             highlightthickness=1, cursor="hand2")
            card.pack(fill=tk.X, pady=3)
            # Header row
            hdr = tk.Frame(card, bg=CARD); hdr.pack(fill=tk.X, padx=12, pady=(10,4))
            tk.Label(hdr, text=f"⊡  {p['name']}", font=(FONT,10,"bold"),
                     fg=TEXT, bg=CARD).pack(side=tk.LEFT)
            created = p.get("updated") or p.get("created","")
            tk.Label(hdr, text=created, font=(FONT,7), fg=DIM, bg=CARD).pack(side=tk.RIGHT)
            # Info row
            info = tk.Frame(card, bg=CARD); info.pack(fill=tk.X, padx=12, pady=(0,10))
            res_text = f"{p['width']} × {p['height']} @ {p['frequency']}Hz  {p.get('bpp',32)}bpp"
            tk.Label(info, text=res_text, font=(MONO,9,"bold"),
                     fg=CYAN, bg=CARD).pack(side=tk.LEFT)
            tk.Label(info, text=p.get("monitor_name","—"), font=(FONT,8),
                     fg=MUTED, bg=CARD).pack(side=tk.LEFT, padx=12)

            def _bind_card(c, pr):
                for widget in [c] + c.winfo_children() + [gc for ch in c.winfo_children() for gc in ch.winfo_children()]:
                    try:
                        widget.bind("<Button-1>", lambda e, cc=c, pp=pr: self._select_card(cc, pp))
                        widget.bind("<Enter>", lambda e, cc=c: cc.config(bg=HOVER) if cc!=self._sel_card else None)
                        widget.bind("<Leave>", lambda e, cc=c: cc.config(bg=CARD) if cc!=self._sel_card else None)
                    except: pass
                self._sf.bind_child_scroll(c)
            _bind_card(card, p)
            self._cards.append((card, p))
        self._sel_card = None

    def _select_card(self, card, profile):
        if hasattr(self,"_sel_card") and self._sel_card:
            recolor(self._sel_card, CARD, BORDER)
        recolor(card, CARD2, CYAN)
        self._sel_card = card; self._selected = profile

    def _add(self):
        self._ensure_monitors()
        d = ProfileDialog(self, self._displays, self._monitors)
        self.wait_window(d)
        if d.result:
            r = d.result
            try:
                ProfileEngine.add(r["name"], r["monitor_name"], r["monitor_device"],
                                  r["width"], r["height"], r["frequency"], r["bpp"],
                                  r.get("disable_monitors", []), r.get("monitor_actions", {}),
                                  r.get("monitor_adapter_id", ""))
            except ValueError as exc:
                self._toast.show(str(exc), RED)
                return
            n_act = len(r.get("monitor_actions", {}))
            suffix = f" + {n_act} monitor action(s)" if n_act else ""
            self._toast.show(f"Profile '{r['name']}' created{suffix}", GREEN)
            self._load()

    def _edit(self):
        if not self._selected:
            self._toast.show("Select a profile first", ORANGE); return
        self._ensure_monitors()
        d = ProfileDialog(self, self._displays, self._monitors, self._selected)
        self.wait_window(d)
        if d.result:
            r = d.result
            try:
                ProfileEngine.edit(self._selected["id"], **r)
            except ValueError as exc:
                self._toast.show(str(exc), RED)
                return
            self._toast.show("Profile updated", GREEN)
            self._load()

    def _delete(self):
        if not self._selected:
            self._toast.show("Select a profile first", RED); return
        if messagebox.askyesno("Delete Profile",
                               f"Delete '{self._selected['name']}'?", parent=self):
            try:
                ProfileEngine.delete(self._selected["id"])
            except ValueError as exc:
                self._toast.show(str(exc), RED)
                return
            self._toast.show("Profile deleted", ORANGE)
            self._load()

    def _apply(self):
        if not self._selected:
            self._toast.show("Select a profile first", RED); return
        ok, msg = ProfileEngine.apply(self._selected)
        self._toast.show(msg, GREEN if ok else RED)


# ── Monitors Tab ──────────────────────────────────────────────────────
class MonitorsTab(tk.Frame):
    def __init__(self, parent, toast, admin):
        super().__init__(parent, bg=BG)
        self._toast   = toast
        self._admin   = admin
        self._monitors = []
        self._loaded  = False   # lazy: load on first Refresh click
        self._build()

    def _build(self):
        # Header
        hdr = tk.Frame(self, bg=BG); hdr.pack(fill=tk.X, padx=20, pady=(16,0))
        tk.Label(hdr, text="◉  DEVICE MANAGER — MONITORS", font=(FONT,12,"bold"),
                 fg=CYAN, bg=BG).pack(side=tk.LEFT)
        btn(hdr,"↺ Refresh", self._load, fg=MUTED, bg=CARD2).pack(side=tk.RIGHT)

        # Admin warning
        if not self._admin:
            warn = tk.Frame(self, bg=TINT_ORANGE,
                            highlightbackground=ORANGE, highlightthickness=1)
            warn.pack(fill=tk.X, padx=20, pady=8)
            tk.Label(warn,
                     text="⚠  Administrator rights required to enable/disable monitors.\n"
                          "   Restart the app as Administrator for full functionality.",
                     font=(FONT,8), fg=ORANGE, bg=TINT_ORANGE,
                     justify=tk.LEFT, padx=12, pady=8).pack(anchor=tk.W)

        # TrueStretch info
        info = tk.Frame(self, bg=CARD, highlightbackground=BORDER, highlightthickness=1)
        info.pack(fill=tk.X, padx=20, pady=(0,8))
        tk.Label(info,
                 text="ℹ  TrueStretch: Disable secondary monitors so games stretch to primary display's native resolution.",
                 font=(FONT,8), fg=MUTED, bg=CARD, padx=12, pady=7, justify=tk.LEFT).pack(anchor=tk.W)

        sep(self).pack(fill=tk.X, padx=20, pady=(0,8))

        # Bulk actions
        bulk = tk.Frame(self, bg=BG); bulk.pack(fill=tk.X, padx=20, pady=(0,10))
        section_label(bulk,"BULK:").pack(side=tk.LEFT)
        btn(bulk,"✓ Enable All", self._enable_all, fg=BG, bg=GREEN).pack(side=tk.LEFT, padx=6)
        btn(bulk,"✕ Disable All", self._disable_all, fg=BG, bg=RED).pack(side=tk.LEFT)

        # Monitor list
        self._sf = ScrollFrame(self, bg=BG)
        self._sf.pack(fill=tk.BOTH, expand=True, padx=20, pady=(0,16))
        self._status_lbl = tk.Label(self, font=(FONT,8), fg=MUTED, bg=BG,
                                     text="Click  \u21ba Refresh  to load monitor list")
        self._status_lbl.pack(pady=(0,8))

    def _load(self):
        self._status_lbl.config(text="Loading monitors…")
        self.update_idletasks()
        for w in self._sf.inner.winfo_children():
            w.destroy()
        from engines import MonitorEngine
        monitors, err = MonitorEngine.get_monitors()
        self._loaded = True
        if err and not monitors:
            tk.Label(self._sf.inner, text=f"Error: {err}",
                     font=(FONT,9), fg=RED, bg=BG).pack(pady=20)
            self._status_lbl.config(text=f"Error: {err}")
            return
        self._monitors = monitors
        self._status_lbl.config(text=f"{len(monitors)} monitor(s) found in Device Manager")
        for m in monitors:
            self._make_row(m)

    def _make_row(self, m):
        row = tk.Frame(self._sf.inner, bg=CARD,
                        highlightbackground=BORDER, highlightthickness=1)
        row.pack(fill=tk.X, pady=3)
        left = tk.Frame(row, bg=CARD); left.pack(side=tk.LEFT, fill=tk.BOTH, expand=True, padx=12, pady=10)
        tk.Label(left, text=m["name"], font=(FONT,9,"bold"), fg=TEXT, bg=CARD).pack(anchor=tk.W)
        tk.Label(left, text=m["instance_id"], font=(MONO,7), fg=DIM, bg=CARD).pack(anchor=tk.W)

        right = tk.Frame(row, bg=CARD); right.pack(side=tk.RIGHT, padx=12, pady=10)
        badge_txt = "● ACTIVE" if m["enabled"] else "○ DISABLED"
        badge_col = GREEN if m["enabled"] else RED
        tk.Label(right, text=badge_txt, font=(FONT,8,"bold"),
                 fg=badge_col, bg=CARD).pack(side=tk.LEFT, padx=8)
        if m["enabled"]:
            btn(right,"DISABLE", lambda iid=m["instance_id"],r=row: self._toggle(iid,False,r),
                fg=BG, bg=RED, pad_x=10, pad_y=5).pack(side=tk.LEFT, padx=(0,4))
        else:
            btn(right,"ENABLE", lambda iid=m["instance_id"],r=row: self._toggle(iid,True,r),
                fg=BG, bg=GREEN, pad_x=10, pad_y=5).pack(side=tk.LEFT, padx=(0,4))
        # Device removal is a separate Advanced action and is only offered
        # for a verified non-present (ghost) PnP instance.
        if m.get("present") is False:
            btn(right, "⊘ CLEAN GHOST", lambda iid=m["instance_id"], nm=m["name"]: self._uninstall(iid, nm),
                fg=TEXT, bg=TINT_MAROON, pad_x=8, pad_y=5).pack(side=tk.LEFT)
        self._sf.bind_child_scroll(row)

    def _toggle(self, instance_id, enable, row=None):
        if not self._admin:
            self._toast.show("Need Administrator rights", RED); return
        from engines import MonitorEngine
        ok, msg = MonitorEngine.set_state(instance_id, enable)
        self._toast.show(msg, GREEN if ok else RED)
        if ok: self.after(800, self._load)

    def _uninstall(self, instance_id, name):
        if not self._admin:
            self._toast.show("Need Administrator rights", RED); return
        from engines import MonitorEngine
        current, err = MonitorEngine.get_monitors()
        ghost = next((m for m in current if m.get("instance_id") == instance_id), None)
        if err or ghost is None or ghost.get("present", True) is not False:
            self._toast.show("Ghost cleanup requires a fresh verified non-present device", ORANGE)
            return
        if not messagebox.askyesno("Uninstall Monitor",
                                    f"Remove '{name}' from Device Manager?\n\n"
                                    f"This will uninstall the ghost/phantom entry.\n"
                                    f"The device will re-appear if plugged in again.",
                                    parent=self):
            return
        ok, msg = MonitorEngine.remove_device(instance_id)
        self._toast.show(msg, GREEN if ok else RED)
        if ok: self.after(800, self._load)

    def _enable_all(self):
        if not self._admin:
            self._toast.show("Need Administrator rights", RED); return
        if not self._monitors:
            self._toast.show("No monitors found", ORANGE); return
        from engines import MonitorEngine
        results = MonitorEngine.set_all(True, self._monitors)
        ok_count = sum(1 for _,ok,_ in results if ok)
        self._toast.show(f"Enabled {ok_count}/{len(results)} monitors", GREEN)
        self.after(1000, self._load)

    def _disable_all(self):
        if not self._admin:
            self._toast.show("Need Administrator rights", RED); return
        if not self._monitors:
            self._toast.show("No monitors found", ORANGE); return
        if not messagebox.askyesno("Disable All Monitors",
                                    "This will disable ALL monitors in Device Manager.\n"
                                    "Your screen may go black temporarily.\n\nContinue?",
                                    parent=self):
            return
        from engines import MonitorEngine
        results = MonitorEngine.set_all(False, self._monitors)
        ok_count = sum(1 for _,ok,_ in results if ok)
        self._toast.show(f"Disabled {ok_count}/{len(results)} monitors", ORANGE)
        self.after(1000, self._load)


# ── Topology Tab ──────────────────────────────────────────────────────
import subprocess

class TopologyTab(tk.Frame):
    def __init__(self, parent, toast, admin):
        super().__init__(parent, bg=BG)
        self._toast = toast
        self._admin = admin
        self._all_displays = []   # raw from API
        self._displays = []       # filtered list shown in UI
        self._selected = set()
        self._rows = []
        self._show_phantoms = False
        self._hidden = set()      # user-hidden display names
        self._saved_layout = {}   # saved positions {device_name: {x,y,w,h,freq}}
        self._build()

    def _build(self):
        hdr = tk.Frame(self, bg=BG); hdr.pack(fill=tk.X, padx=20, pady=(16,0))
        tk.Label(hdr, text="▦  TOPOLOGY & DISPLAYS", font=(FONT,12,"bold"),
                 fg=CYAN, bg=BG).pack(side=tk.LEFT)
        btn(hdr,"↺ Refresh", self._load, fg=MUTED, bg=CARD2).pack(side=tk.RIGHT)

        presets_frame = tk.Frame(self, bg=BG)
        presets_frame.pack(fill=tk.X, padx=20, pady=16)
        section_label(presets_frame, "QUICK PRESETS").pack(anchor=tk.W, pady=(0, 8))
        btn_row = tk.Frame(presets_frame, bg=BG)
        btn_row.pack(fill=tk.X)
        for text, arg, color in [("▤ PC Screen Only","/internal",TINT_ORANGE),("⧉ Duplicate","/clone",TINT_BLUE),
                                  ("▦ Extend","/extend",TINT_TEAL),("▥ Second Screen","/external",TINT_PINK)]:
            f = tk.Frame(btn_row, bg=color, highlightbackground=BORDER, highlightthickness=1)
            f.pack(side=tk.LEFT, fill=tk.X, expand=True, padx=4)
            tk.Button(f, text=text, font=(FONT,9,"bold"), fg=TEXT, bg=color, activeforeground=TEXT,
                      activebackground=HOVER, relief=tk.FLAT, bd=0, cursor="hand2", pady=16,
                      command=lambda a=arg: self._quick_switch(a)).pack(fill=tk.BOTH, expand=True)

        sep(self).pack(fill=tk.X, padx=20, pady=(0,8))

        tb = tk.Frame(self, bg=BG); tb.pack(fill=tk.X, padx=20, pady=(8,4))
        section_label(tb, "DISPLAY ADAPTERS").pack(side=tk.LEFT)
        btn(tb, "▶ DISCONNECT SELECTED", self._run_disconnect, fg=BG, bg=RED, bold=True).pack(side=tk.RIGHT, padx=(0,4))
        btn(tb, "▶ EXTEND SELECTED", self._run_extend, fg=BG, bg=GREEN, bold=True).pack(side=tk.RIGHT, padx=4)

        # Filter bar
        fb = tk.Frame(self, bg=BG); fb.pack(fill=tk.X, padx=20, pady=(2,4))
        tk.Label(fb, text="Click to select → then DISCONNECT or EXTEND selected displays",
                 font=(FONT,8), fg=MUTED, bg=BG).pack(side=tk.LEFT)
        self._phantom_btn = btn(fb, "◎ Show phantom displays", self._toggle_phantoms, fg=MUTED, bg=CARD2)
        self._phantom_btn.pack(side=tk.RIGHT)

        self._sf = ScrollFrame(self, bg=BG)
        self._sf.pack(fill=tk.BOTH, expand=True, padx=20, pady=(0,16))
        self.after(200, self._load)

    def _quick_switch(self, arg):
        try:
            subprocess.Popen(["displayswitch.exe", arg])
            self._toast.show(f"Applying preset: {arg}", GREEN)
            self.after(2000, self._load)
        except Exception as e:
            self._toast.show(f"Failed: {e}", RED)

    def _toggle_phantoms(self):
        self._show_phantoms = not self._show_phantoms
        txt = "◎ Hide phantom displays" if self._show_phantoms else "◎ Show phantom displays"
        self._phantom_btn.config(text=txt)
        self._load()

    def _is_phantom(self, d):
        """A phantom display has no monitor attached and is disconnected."""
        return not d.get("active") and not d.get("monitor_name")

    def _load(self):
        for w in self._sf.inner.winfo_children(): w.destroy()
        self._selected.clear(); self._rows.clear()
        self._all_displays = ResolutionEngine.get_all_displays()
        # Always capture current layout of active displays
        self._saved_layout.update(ResolutionEngine.get_layout())
        # Filter: hide phantoms unless toggled, and hide user-hidden entries
        self._displays = []
        for d in self._all_displays:
            if d["name"] in self._hidden:
                continue
            if self._is_phantom(d) and not self._show_phantoms:
                continue
            self._displays.append(d)
        if not self._displays:
            tk.Label(self._sf.inner, text="No displays found.", font=(FONT,9), fg=MUTED, bg=BG).pack(pady=20)
            return
        for idx, d in enumerate(self._displays):
            self._make_row(d, idx)

    def _make_row(self, d, idx):
        is_primary = d.get("primary", False)
        is_active = d.get("active", True)
        mon_name = d.get("monitor_name", "")

        row = tk.Frame(self._sf.inner, bg=CARD, highlightbackground=BORDER, highlightthickness=1, cursor="hand2")
        row.pack(fill=tk.X, pady=3)

        left = tk.Frame(row, bg=CARD)
        left.pack(side=tk.LEFT, fill=tk.BOTH, expand=True, padx=12, pady=10)

        title = d["string"] + (f"  —  {mon_name}" if mon_name else "")
        lbl_title = tk.Label(left, text=title, font=(FONT,9,"bold"), fg=(TEXT if is_active else DIM), bg=CARD)
        lbl_title.pack(anchor=tk.W)

        tag = d["name"]
        if is_primary: status, status_col = f"★ Primary  ·  {tag}", GREEN
        elif is_active: status, status_col = f"● Extended  ·  {tag}", CYAN
        else:           status, status_col = f"○ Disconnected  ·  {tag}", RED
        lbl_status = tk.Label(left, text=status, font=(FONT,8,"bold"), fg=status_col, bg=CARD)
        lbl_status.pack(anchor=tk.W, pady=(2,0))

        right = tk.Frame(row, bg=CARD); right.pack(side=tk.RIGHT, padx=12, pady=10)
        dn = d["name"]
        if is_active and not is_primary:
            btn(right, "DISCONNECT", lambda n=dn: self._disconnect(n), fg=BG, bg=RED, pad_x=10, pad_y=6).pack(side=tk.LEFT, padx=3)
            btn(right, "DUPLICATE", lambda n=dn: self._duplicate(n), fg=BG, bg=PURPLE, pad_x=10, pad_y=6).pack(side=tk.LEFT, padx=3)
            btn(right, "MAKE MAIN", lambda n=dn: self._make_main(n), fg=BG, bg=CYAN, bold=True, pad_x=10, pad_y=6).pack(side=tk.LEFT, padx=3)
        elif not is_active:
            btn(right, "EXTEND", lambda n=dn: self._extend(n), fg=BG, bg=GREEN, pad_x=10, pad_y=6).pack(side=tk.LEFT, padx=3)
            btn(right, "✕", lambda n=dn: self._hide_display(n), fg=MUTED, bg=CARD2, pad_x=8, pad_y=6).pack(side=tk.LEFT, padx=3)

        # All non-primary displays are selectable
        if not is_primary:
            def _click(e, i=idx, r=row): self._toggle_select(i, r)
            for w in (row, left, lbl_title, lbl_status): w.bind("<Button-1>", _click)

        def _enter(e, r=row, i=idx):
            if i not in self._selected:
                for w in [r]+list(r.winfo_children()):
                    try: w.config(bg=HOVER)
                    except: pass
                    for gc in w.winfo_children():
                        try: gc.config(bg=HOVER)
                        except: pass
        def _leave(e, r=row, i=idx):
            bg_c = CARD2 if i in self._selected else CARD
            for w in [r]+list(r.winfo_children()):
                try: w.config(bg=bg_c)
                except: pass
                for gc in w.winfo_children():
                    try: gc.config(bg=bg_c)
                    except: pass
        row.bind("<Enter>", _enter); row.bind("<Leave>", _leave)
        self._sf.bind_child_scroll(row)
        self._rows.append((row, idx))

    def _toggle_select(self, idx, row):
        if idx in self._selected:
            self._selected.discard(idx)
            row.config(bg=CARD, highlightbackground=BORDER)
            for ch in row.winfo_children():
                try: ch.config(bg=CARD)
                except: pass
                for gc in ch.winfo_children():
                    try: gc.config(bg=CARD)
                    except: pass
        else:
            self._selected.add(idx)
            hl_col = GREEN if not self._displays[idx].get("active") else RED
            row.config(bg=CARD2, highlightbackground=hl_col)
            for ch in row.winfo_children():
                try: ch.config(bg=CARD2)
                except: pass
                for gc in ch.winfo_children():
                    try: gc.config(bg=CARD2)
                    except: pass

    def _disconnect(self, dn):
        # Save layout before disconnect
        self._saved_layout.update(ResolutionEngine.get_layout())
        ok, msg = ResolutionEngine.disconnect_display(dn)
        self._toast.show(msg, GREEN if ok else RED)
        if ok: self.after(500, self._load)

    def _extend(self, dn):
        ok, msg = ResolutionEngine.connect_extend(dn, self._saved_layout)
        self._toast.show(msg, GREEN if ok else RED)
        if ok: self.after(500, self._load)

    def _duplicate(self, dn):
        primary = next((d["name"] for d in self._displays if d.get("primary")), None)
        if not primary: self._toast.show("No primary display found", RED); return
        ok, msg = ResolutionEngine.duplicate_display(dn, primary)
        self._toast.show(msg, GREEN if ok else RED)
        if ok: self.after(500, self._load)

    def _hide_display(self, dn):
        self._hidden.add(dn)
        self._toast.show(f"Hidden {dn} from list", MUTED)
        self._load()

    def _run_disconnect(self):
        active_sel = [idx for idx in self._selected if self._displays[idx].get("active") and not self._displays[idx].get("primary")]
        if not active_sel: self._toast.show("No active displays selected", ORANGE); return
        # Save layout before bulk disconnect
        self._saved_layout.update(ResolutionEngine.get_layout())
        ok_count = sum(1 for idx in active_sel if ResolutionEngine.disconnect_display(self._displays[idx]["name"])[0])
        self._toast.show(f"Disconnected {ok_count}/{len(active_sel)} display(s)", GREEN if ok_count else RED)
        self.after(500, self._load)

    def _run_extend(self):
        inactive_sel = [idx for idx in self._selected if not self._displays[idx].get("active")]
        if not inactive_sel: self._toast.show("No disconnected displays selected", ORANGE); return
        ok_count = sum(1 for idx in inactive_sel if ResolutionEngine.connect_extend(self._displays[idx]["name"], self._saved_layout)[0])
        self._toast.show(f"Extended {ok_count}/{len(inactive_sel)} display(s)", GREEN if ok_count else RED)
        self.after(500, self._load)

    def _make_main(self, dn):
        ok, msg = ResolutionEngine.set_primary(dn)
        self._toast.show(msg, GREEN if ok else RED)
        if ok: self.after(500, self._load)
