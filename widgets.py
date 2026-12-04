import tkinter as tk
from tkinter import messagebox

# ── Theme ──────────────────────────────────────────────────────────────
BG      = "#0D0F14"
CARD    = "#161B27"
CARD2   = "#1E2535"
HOVER   = "#242D40"
BORDER  = "#252D40"
ACCENT  = "#4F8EF7"
CYAN    = "#00D4FF"
RED     = "#FF4D6A"
GREEN   = "#2EE59D"
ORANGE  = "#FF8C42"
PURPLE  = "#B86EFF"
YELLOW  = "#FFD166"
TEXT    = "#E8EDF5"
MUTED   = "#6B7A99"
DIM     = "#3D4B6B"
FONT    = "Segoe UI"
MONO    = "Consolas"

# ── State tints (dark backgrounds for colored states) ──────────────────
TINT_GREEN  = "#0D2A1A"   # enable / on
TINT_RED    = "#2A0D10"   # disable / off
TINT_ORANGE = "#2A1A10"   # warning / PC-screen preset
TINT_BLUE   = "#1A2A3A"   # duplicate preset
TINT_TEAL   = "#1A3A2A"   # extend preset
TINT_PINK   = "#3A1A2A"   # second-screen preset
TINT_MAROON = "#3A2030"   # uninstall button
# Warning note box
NOTE_BG     = "#1A1E10"
NOTE_BORDER = "#3A4A20"
NOTE_FG     = "#A0B840"

# ── Scrollable Frame ───────────────────────────────────────────────────
class ScrollFrame(tk.Frame):
    def __init__(self, parent, bg=BG, **kw):
        super().__init__(parent, bg=bg, **kw)
        self._canvas = tk.Canvas(self, bg=bg, highlightthickness=0, bd=0)
        self._sb = tk.Scrollbar(self, orient=tk.VERTICAL, command=self._canvas.yview,
                                 troughcolor=CARD, bg=CARD2, activebackground=CYAN,
                                 highlightthickness=0, bd=0, width=6)
        self._canvas.configure(yscrollcommand=self._sb.set)
        self._sb.pack(side=tk.RIGHT, fill=tk.Y)
        self._canvas.pack(side=tk.LEFT, fill=tk.BOTH, expand=True)
        self.inner = tk.Frame(self._canvas, bg=bg)
        self._win = self._canvas.create_window((0,0), window=self.inner, anchor=tk.NW)
        self.inner.bind("<Configure>", lambda e: self._canvas.configure(
            scrollregion=self._canvas.bbox("all")))
        self._canvas.bind("<Configure>", lambda e: self._canvas.itemconfig(self._win, width=e.width))
        # Bind scroll only when mouse is hovering over this frame (avoids stealing events from modals)
        self._canvas.bind("<Enter>", self._activate_scroll)
        self._canvas.bind("<Leave>", self._deactivate_scroll)
        self.inner.bind("<Enter>", self._activate_scroll)
        self.inner.bind("<Leave>", self._deactivate_scroll)

    def _activate_scroll(self, e=None):
        self._canvas.bind_all("<MouseWheel>", self._scroll)

    def _deactivate_scroll(self, e=None):
        self._canvas.unbind_all("<MouseWheel>")

    def bind_child_scroll(self, widget):
        """Call this on rows added to inner so they also activate scroll."""
        widget.bind("<Enter>", self._activate_scroll)
        widget.bind("<Leave>", self._deactivate_scroll)

    def _scroll(self, e):
        self._canvas.yview_scroll(int(-1*(e.delta/120)), "units")

# ── Toast Notification ─────────────────────────────────────────────────
class Toast:
    def __init__(self, root):
        self.root = root
        self._lbl = None

    def show(self, msg, color=GREEN, duration=3000):
        if self._lbl:
            try: self._lbl.destroy()
            except: pass
        f = tk.Frame(self.root, bg=CARD2, highlightbackground=color, highlightthickness=1)
        lbl = tk.Label(f, text=msg, font=(FONT,9), fg=color, bg=CARD2, padx=16, pady=8)
        lbl.pack()
        f.place(relx=0.5, rely=0.97, anchor=tk.S)
        self._lbl = f
        self.root.after(duration, self._hide)

    def _hide(self):
        try:
            if self._lbl: self._lbl.destroy(); self._lbl=None
        except: pass

# ── Icon Button ───────────────────────────────────────────────────────
def btn(parent, text, cmd, fg=TEXT, bg=CARD2, pad_x=14, pad_y=7, font_size=9, bold=False):
    weight = "bold" if bold else "normal"
    b = tk.Button(parent, text=text, command=cmd, font=(FONT, font_size, weight),
                  fg=fg, bg=bg, activeforeground=TEXT, activebackground=HOVER,
                  relief=tk.FLAT, bd=0, cursor="hand2", padx=pad_x, pady=pad_y)
    b.bind("<Enter>", lambda e: b.config(bg=_lighten(bg)))
    b.bind("<Leave>", lambda e: b.config(bg=bg))
    return b

def recolor(widget, bg, border=None):
    """Set bg on a widget + its direct children; optionally set highlightbackground."""
    try:
        widget.config(bg=bg, highlightbackground=border) if border is not None else widget.config(bg=bg)
    except: pass
    for c in widget.winfo_children():
        try: c.config(bg=bg)
        except: pass

def _lighten(hex_color):
    try:
        h=hex_color.lstrip("#")
        r,g,b=[min(255,int(h[i:i+2],16)+20) for i in (0,2,4)]
        return f"#{r:02X}{g:02X}{b:02X}"
    except: return hex_color

# ── Section Label ─────────────────────────────────────────────────────
def section_label(parent, text, fg=MUTED, bg=BG):
    return tk.Label(parent, text=text, font=(FONT,8,"bold"), fg=fg, bg=bg)

# ── Separator ─────────────────────────────────────────────────────────
def sep(parent, bg=BORDER):
    return tk.Frame(parent, bg=bg, height=1)

# ── Status Badge ──────────────────────────────────────────────────────
def status_badge(parent, text, ok=True, bg=CARD):
    color = GREEN if ok else RED
    f = tk.Frame(parent, bg=color, padx=1, pady=1)
    tk.Label(f, text=text, font=(FONT,7,"bold"), fg=BG, bg=color, padx=6, pady=2).pack()
    return f

# ── Modal Dialog Base ─────────────────────────────────────────────────
class Modal(tk.Toplevel):
    def __init__(self, parent, title, width=460, height=420):
        super().__init__(parent)
        self.title(title)
        self.configure(bg=BG)
        self.resizable(False, False)
        self.transient(parent)
        self.grab_set()
        sw, sh = self.winfo_screenwidth(), self.winfo_screenheight()
        x = (sw-width)//2; y = (sh-height)//2
        self.geometry(f"{width}x{height}+{x}+{y}")
        self.result = None

    def _header(self, text):
        tk.Label(self, text=text, font=(FONT,13,"bold"), fg=CYAN, bg=BG).pack(pady=(20,4))
        sep(self).pack(fill=tk.X, padx=20, pady=(0,16))

    def _field(self, parent, label, var, placeholder=""):
        tk.Label(parent, text=label, font=(FONT,8,"bold"), fg=MUTED, bg=BG).pack(anchor=tk.W)
        # NOTE: Must separate creation from .pack() — pack() returns None!
        e = tk.Entry(parent, textvariable=var, font=(MONO,10), fg=TEXT, bg=CARD2,
                     insertbackground=CYAN, relief=tk.FLAT, bd=0)
        e.pack(fill=tk.X, pady=(2,10), ipady=6)
        if placeholder and not var.get():
            e.insert(0, placeholder)  # only works because e is the widget, not pack()'s return
        return e

    def _footer(self, ok_text="SAVE", ok_cmd=None, ok_color=CYAN):
        sep(self).pack(fill=tk.X, padx=20, pady=(8,12))
        row = tk.Frame(self, bg=BG); row.pack(padx=20)
        btn(row, "CANCEL", self.destroy, fg=MUTED, bg=CARD2).pack(side=tk.LEFT, padx=(0,8))
        btn(row, ok_text, ok_cmd or self.destroy, fg=BG, bg=ok_color, bold=True).pack(side=tk.LEFT)
