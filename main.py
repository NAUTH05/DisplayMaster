"""
DISPLAY MASTER — Resolution & Monitor Manager
"""
import sys, os
import tkinter as tk
from engines import ResolutionEngine, is_admin, elevate
from widgets import *
from tabs import ResolutionTab, ProfilesTab, MonitorsTab, TopologyTab

ADMIN = is_admin()

class DisplayMaster(tk.Tk):
    def __init__(self):
        super().__init__()
        self._tab_idx = 0
        self._displays = ResolutionEngine.get_displays()
        self._build_window()
        self._build_ui()

    def _build_window(self):
        self.title("Display Master — Resolution & Monitor Manager")
        self.configure(bg=BG)
        self.resizable(True, True)
        self.minsize(700, 560)
        w, h = 820, 680
        sw, sh = self.winfo_screenwidth(), self.winfo_screenheight()
        h = min(h, sh - 80)
        self.geometry(f"{w}x{h}+{(sw-w)//2}+{(sh-h)//2}")
        self.protocol("WM_DELETE_WINDOW", self.destroy)

    def _build_ui(self):
        # ── Sidebar ──────────────────────────────────────────────────
        sidebar = tk.Frame(self, bg=CARD, width=180)
        sidebar.pack(side=tk.LEFT, fill=tk.Y)
        sidebar.pack_propagate(False)

        # Logo
        tk.Label(sidebar, text="⬡", font=(FONT,26), fg=CYAN, bg=CARD).pack(pady=(24,2))
        tk.Label(sidebar, text="DISPLAY\nMASTER", font=(FONT,9,"bold"),
                 fg=TEXT, bg=CARD, justify=tk.CENTER).pack()
        tk.Label(sidebar, text="v1.0", font=(FONT,7), fg=DIM, bg=CARD).pack(pady=(0,20))
        sep(sidebar, BORDER).pack(fill=tk.X, padx=16, pady=(0,16))

        # Nav buttons
        self._nav_btns = []
        self._nav_accents = []
        tabs_def = [
            ("▤  Resolution",  "resolution"),
            ("⊞  Profiles",    "profiles"),
            ("◉  Monitors",    "monitors"),
            ("▦  Topology",    "topology"),
        ]
        for i, (label, key) in enumerate(tabs_def):
            row = tk.Frame(sidebar, bg=CARD)
            row.pack(fill=tk.X)
            accent = tk.Frame(row, width=3, bg=CARD)
            accent.pack(side=tk.LEFT, fill=tk.Y)
            b = tk.Button(row, text=label, font=(FONT,9,"bold"),
                          fg=MUTED, bg=CARD, activeforeground=TEXT,
                          activebackground=HOVER, relief=tk.FLAT, bd=0,
                          cursor="hand2", anchor=tk.W, padx=16, pady=12,
                          command=lambda idx=i: self._switch(idx))
            b.pack(side=tk.LEFT, fill=tk.X, expand=True)
            self._nav_btns.append(b)
            self._nav_accents.append(accent)

        # Admin indicator
        sep(sidebar, BORDER).pack(fill=tk.X, padx=16, pady=16, side=tk.BOTTOM)
        admin_color = GREEN if ADMIN else ORANGE
        admin_text = "● Admin" if ADMIN else "○ No Admin"
        tk.Label(sidebar, text=admin_text, font=(FONT,8,"bold"),
                 fg=admin_color, bg=CARD).pack(side=tk.BOTTOM, pady=(0,4))
        tk.Label(sidebar, text="PRIVILEGES", font=(FONT,7),
                 fg=DIM, bg=CARD).pack(side=tk.BOTTOM)

        if not ADMIN:
            rb = tk.Button(sidebar, text="▲ Run as Admin",
                           font=(FONT,8,"bold"), fg=BG, bg=ORANGE,
                           relief=tk.FLAT, bd=0, cursor="hand2", pady=6,
                           command=elevate)
            rb.pack(side=tk.BOTTOM, fill=tk.X, padx=12, pady=(0,8))

        # ── Main content area ────────────────────────────────────────
        self._content = tk.Frame(self, bg=BG)
        self._content.pack(side=tk.LEFT, fill=tk.BOTH, expand=True)

        # Toast
        self._toast = Toast(self._content)

        # Build all tabs
        self._tabs = [
            ResolutionTab(self._content, self._toast),
            ProfilesTab(self._content, self._toast, self._displays),
            MonitorsTab(self._content, self._toast, ADMIN),
            TopologyTab(self._content, self._toast, ADMIN),
        ]

        self._switch(0)

    def _switch(self, idx):
        for i, (b, t, a) in enumerate(zip(self._nav_btns, self._tabs, self._nav_accents)):
            if i == idx:
                b.config(fg=CYAN, bg=HOVER)
                a.config(bg=CYAN)
                t.pack(fill=tk.BOTH, expand=True)
            else:
                b.config(fg=MUTED, bg=CARD)
                a.config(bg=CARD)
                t.pack_forget()
        self._tab_idx = idx


if __name__ == "__main__":
    app = DisplayMaster()
    app.mainloop()
