"""Speicher-Analyse – zeigt als Treemap und Liste, welche Ordner/Dateien viel Platz belegen.

Start:  python speicher_analyse.py  [optional: Startordner]
Benötigt nur Python 3 (tkinter ist enthalten), keine Zusatzpakete.
"""
import ctypes
import heapq
import os
import shutil
import string
import subprocess
import sys
import threading
import time
import tkinter as tk
from tkinter import filedialog, messagebox, ttk

APP_TITLE = "Speicher-Analyse"
FONT = ("Segoe UI", 9)
FONT_SMALL = ("Segoe UI", 8)
FONT_BOLD = ("Segoe UI", 8, "bold")
TOP_FILES = 500

# --------------------------------------------------------------------------- Dateitypen
CATEGORIES = [
    ("Video", "#e15759", ".mp4 .mkv .avi .mov .wmv .m4v .webm .flv .mpg .mpeg .ts .m2ts .vob"),
    ("Bilder", "#f28e2b", ".jpg .jpeg .png .gif .bmp .tif .tiff .heic .raw .cr2 .cr3 .nef .arw .dng .psd .webp .svg .ico"),
    ("Audio", "#edc948", ".mp3 .wav .flac .aac .ogg .m4a .wma .opus .aiff"),
    ("Archive", "#b07aa1", ".zip .rar .7z .tar .gz .bz2 .xz .iso .img .vhd .vhdx .vmdk .cab .wim .esd"),
    ("Programm", "#4e79a7", ".exe .dll .msi .sys .so .bin .pak .dat .appx .msix .ocx .mui .cat"),
    ("Dokumente", "#59a14f", ".pdf .doc .docx .xls .xlsx .ppt .pptx .txt .odt .ods .rtf .csv .md .epub .one .pst .ost"),
    ("Code", "#76b7b2", ".py .pyc .js .ts .java .class .jar .c .cpp .h .cs .go .rs .json .xml .html .css .db .sqlite .log .node"),
]
OTHER = ("Sonstige", "#a0a0a0")
EXT_MAP = {}
for _name, _color, _exts in CATEGORIES:
    for _e in _exts.split():
        EXT_MAP[_e] = (_name, _color)

DIR_FRAMES = ["#2b3a52", "#3a4d6b", "#4a6185", "#5a759e", "#6a88b3"]
DIR_LEAF = "#8796ad"
BG = "#1e1e1e"


def category(name):
    return EXT_MAP.get(os.path.splitext(name)[1].lower(), OTHER)


def fmt_size(n):
    n = float(n)
    for unit in ("B", "KB", "MB", "GB", "TB"):
        if abs(n) < 1024 or unit == "TB":
            if unit == "B":
                return f"{int(n)} B"
            return f"{n:.1f} {unit}".replace(".", ",")
        n /= 1024


def fmt_int(n):
    return f"{n:,}".replace(",", ".")


# --------------------------------------------------------------------------- Datenmodell
class Node:
    __slots__ = ("name", "path", "is_dir", "size", "files", "children", "parent", "error")

    def __init__(self, name, path, is_dir, parent=None, size=0):
        self.name = name
        self.path = path
        self.is_dir = is_dir
        self.size = size
        self.files = 0 if is_dir else 1
        self.children = [] if is_dir else None
        self.parent = parent
        self.error = False


class Scanner:
    """Durchsucht einen Ordner im Hintergrund-Thread (iterativ, folgt keinen Links/Junctions)."""

    def __init__(self, root_path):
        self.root_path = os.path.abspath(root_path)
        self.files = 0
        self.dirs = 0
        self.bytes = 0
        self.errors = 0
        self.current = ""
        self.cancelled = False
        self.done = False
        self.root = None
        self.top_files = []          # Heap (size, counter, node)
        self.ext_stats = {}          # ext -> [size, count]
        self.duration = 0.0

    def start(self):
        threading.Thread(target=self._run, daemon=True).start()

    def _run(self):
        t0 = time.time()
        name = os.path.basename(self.root_path.rstrip("\\/")) or self.root_path
        root = Node(name, self.root_path, True)
        stack, order = [root], []
        heap, counter = self.top_files, 0
        ext_stats = self.ext_stats
        while stack and not self.cancelled:
            node = stack.pop()
            order.append(node)
            self.dirs += 1
            self.current = node.path
            try:
                with os.scandir(node.path) as it:
                    for e in it:
                        try:
                            if e.is_symlink():
                                continue
                            if e.is_dir(follow_symlinks=False):
                                if hasattr(e, "is_junction") and e.is_junction():
                                    continue
                                child = Node(e.name, e.path, True, node)
                                node.children.append(child)
                                stack.append(child)
                            else:
                                size = e.stat(follow_symlinks=False).st_size
                                child = Node(e.name, e.path, False, node, size)
                                node.children.append(child)
                                node.size += size
                                node.files += 1
                                self.files += 1
                                self.bytes += size
                                ext = os.path.splitext(e.name)[1].lower() or "(ohne)"
                                st = ext_stats.get(ext)
                                if st is None:
                                    ext_stats[ext] = [size, 1]
                                else:
                                    st[0] += size
                                    st[1] += 1
                                counter += 1
                                if len(heap) < TOP_FILES:
                                    heapq.heappush(heap, (size, counter, child))
                                elif size > heap[0][0]:
                                    heapq.heapreplace(heap, (size, counter, child))
                        except OSError:
                            self.errors += 1
            except OSError:
                node.error = True
                self.errors += 1
        # Größen von unten nach oben aufsummieren
        for node in reversed(order):
            node.children.sort(key=lambda n: n.size, reverse=True)
            if node.parent is not None:
                node.parent.size += node.size
                node.parent.files += node.files
        self.root = root
        self.duration = time.time() - t0
        self.done = True


# --------------------------------------------------------------------------- Treemap-Layout
def squarify(values, x, y, w, h):
    """Squarified-Treemap: values (absteigend sortiert, Summe = w*h) -> Liste von (x, y, w, h)."""
    rects = []
    i, n = 0, len(values)
    while i < n:
        if w <= 0 or h <= 0:
            rects.extend([(x, y, 0, 0)] * (n - i))
            break
        short = min(w, h)
        s2 = short * short
        row_sum = values[i]
        mx = values[i]
        worst = max(s2 * mx / (row_sum * row_sum), (row_sum * row_sum) / (s2 * values[i]))
        j = i + 1
        while j < n:
            v = values[j]
            ns = row_sum + v
            nw = max(s2 * mx / (ns * ns), (ns * ns) / (s2 * v))
            if nw > worst:
                break
            worst, row_sum = nw, ns
            j += 1
        if w >= h:
            rw = row_sum / h
            yy = y
            for k in range(i, j):
                rh = values[k] / rw
                rects.append((x, yy, rw, rh))
                yy += rh
            x += rw
            w -= rw
        else:
            rh = row_sum / w
            xx = x
            for k in range(i, j):
                rw = values[k] / rh
                rects.append((xx, y, rw, rh))
                xx += rw
            y += rh
            h -= rh
        i = j
    return rects


def fit_text(text, width, char_w=6.2):
    maxc = int(width / char_w)
    if maxc <= 1:
        return ""
    return text if len(text) <= maxc else text[: max(1, maxc - 1)] + "…"


# --------------------------------------------------------------------------- Papierkorb
def move_to_recycle_bin(path):
    from ctypes import wintypes

    class SHFILEOPSTRUCTW(ctypes.Structure):
        _fields_ = [
            ("hwnd", wintypes.HWND), ("wFunc", wintypes.UINT),
            ("pFrom", wintypes.LPCWSTR), ("pTo", wintypes.LPCWSTR),
            ("fFlags", ctypes.c_ushort), ("fAnyOperationsAborted", wintypes.BOOL),
            ("hNameMappings", ctypes.c_void_p), ("lpszProgressTitle", wintypes.LPCWSTR),
        ]

    op = SHFILEOPSTRUCTW()
    op.wFunc = 3                      # FO_DELETE
    op.pFrom = path + "\0"            # doppelt nullterminiert
    op.fFlags = 0x40 | 0x10           # FOF_ALLOWUNDO | FOF_NOCONFIRMATION
    res = ctypes.windll.shell32.SHFileOperationW(ctypes.byref(op))
    return res == 0 and not op.fAnyOperationsAborted and not os.path.exists(path)


# --------------------------------------------------------------------------- Oberfläche
class App(tk.Tk):
    def __init__(self, start_path=None):
        super().__init__()
        self.title(APP_TITLE)
        self.geometry("1400x850")
        self.minsize(900, 550)
        self.option_add("*Font", FONT)

        self.scanner = None
        self.root_node = None
        self.current = None
        self.history = []
        self.hits = []
        self.redraw_job = None
        self.list_nodes = {}
        self.top_nodes = {}
        self.sort_col, self.sort_rev = "size", True
        self.depth_var = tk.IntVar(value=3)

        self._build_ui()
        self.bind("<BackSpace>", lambda e: self.go_up())
        self.bind("<Alt-Left>", lambda e: self.go_back())
        self.bind("<F5>", lambda e: self.start_scan(self.root_node.path if self.root_node else None))
        if start_path:
            self.after(200, lambda: self.start_scan(start_path))

    # ---------------------------------------------------------------- Aufbau
    def _build_ui(self):
        style = ttk.Style(self)
        style.configure("Treeview", rowheight=22)

        bar = ttk.Frame(self, padding=(6, 6, 6, 2))
        bar.pack(fill="x")
        ttk.Button(bar, text="📂 Ordner wählen…", command=self.choose_folder).pack(side="left")
        ttk.Label(bar, text="  Laufwerk:").pack(side="left")
        drives = [f"{d}:\\" for d in string.ascii_uppercase if os.path.exists(f"{d}:\\")]
        self.drive_var = tk.StringVar(value=drives[0] if drives else "")
        cb = ttk.Combobox(bar, textvariable=self.drive_var, values=drives, width=6, state="readonly")
        cb.pack(side="left", padx=(2, 2))
        ttk.Button(bar, text="Laufwerk scannen", command=lambda: self.start_scan(self.drive_var.get())).pack(side="left")
        self.cancel_btn = ttk.Button(bar, text="Abbrechen", command=self.cancel_scan, state="disabled")
        self.cancel_btn.pack(side="left", padx=(6, 0))
        ttk.Separator(bar, orient="vertical").pack(side="left", fill="y", padx=10)
        ttk.Button(bar, text="◀ Zurück", command=self.go_back).pack(side="left")
        ttk.Button(bar, text="▲ Übergeordnet", command=self.go_up).pack(side="left", padx=(4, 0))
        ttk.Separator(bar, orient="vertical").pack(side="left", fill="y", padx=10)
        ttk.Label(bar, text="Treemap-Tiefe:").pack(side="left")
        ttk.Spinbox(bar, from_=1, to=6, width=3, textvariable=self.depth_var,
                    command=self.schedule_redraw).pack(side="left", padx=(2, 0))

        self.crumb = ttk.Frame(self, padding=(6, 2))
        self.crumb.pack(fill="x")

        pane = ttk.PanedWindow(self, orient="horizontal")
        pane.pack(fill="both", expand=True, padx=6, pady=4)

        # Treemap
        left = ttk.Frame(pane)
        self.canvas = tk.Canvas(left, bg=BG, highlightthickness=0)
        self.canvas.pack(fill="both", expand=True)
        self.canvas.bind("<Configure>", lambda e: self.schedule_redraw())
        self.canvas.bind("<Motion>", self.on_canvas_motion)
        self.canvas.bind("<Leave>", lambda e: (self.canvas.delete("hl"), self.set_status("")))
        self.canvas.bind("<Double-Button-1>", self.on_canvas_double)
        self.canvas.bind("<Button-1>", self.on_canvas_click)
        self.canvas.bind("<Button-3>", self.on_canvas_right)
        legend = ttk.Frame(left, padding=(0, 4, 0, 0))
        legend.pack(fill="x")
        for name, color in [(c[0], c[1]) for c in CATEGORIES] + [OTHER, ("Ordner", DIR_LEAF)]:
            tk.Label(legend, bg=color, width=2).pack(side="left", padx=(6, 2))
            ttk.Label(legend, text=name, font=FONT_SMALL).pack(side="left")
        pane.add(left, weight=3)

        # Listen
        nb = ttk.Notebook(pane)
        pane.add(nb, weight=2)
        self.nb = nb

        f1 = ttk.Frame(nb)
        self.tree = self._make_tree(f1, [("name", "Name", 260), ("size", "Größe", 85),
                                         ("pct", "Anteil", 140), ("files", "Dateien", 75)])
        self.tree.bind("<Double-1>", self.on_list_double)
        self.tree.bind("<Return>", self.on_list_double)
        self.tree.bind("<Button-3>", lambda e: self.on_tree_right(e, self.tree, self.list_nodes))
        self.tree.bind("<<TreeviewSelect>>", self.on_list_select)
        nb.add(f1, text="Inhalt")

        f2 = ttk.Frame(nb)
        self.top_tree = self._make_tree(f2, [("name", "Datei", 230), ("size", "Größe", 85), ("folder", "Ordner", 400)],
                                        sortable=False)
        self.top_tree.bind("<Double-1>", self.on_top_double)
        self.top_tree.bind("<Button-3>", lambda e: self.on_tree_right(e, self.top_tree, self.top_nodes))
        nb.add(f2, text=f"Größte Dateien")

        f3 = ttk.Frame(nb)
        self.type_tree = self._make_tree(f3, [("name", "Endung", 110), ("cat", "Kategorie", 120), ("size", "Größe", 85),
                                              ("pct", "Anteil", 70), ("count", "Anzahl", 80)], sortable=False)
        nb.add(f3, text="Dateitypen")

        # Statuszeile
        sb = ttk.Frame(self, padding=(6, 0, 6, 4))
        sb.pack(fill="x")
        self.progress = ttk.Progressbar(sb, mode="indeterminate", length=160)
        self.progress.pack(side="right")
        self.status = ttk.Label(sb, text="Wähle einen Ordner oder ein Laufwerk zum Scannen.", anchor="w")
        self.status.pack(side="left", fill="x", expand=True)

        self.menu = tk.Menu(self, tearoff=0)
        self.draw_placeholder()

    def _make_tree(self, parent, cols, sortable=True):
        ids = [c[0] for c in cols[1:]]
        tree = ttk.Treeview(parent, columns=ids, selectmode="browse")
        tree.heading("#0", text=cols[0][1], anchor="w",
                     command=(lambda: self.sort_by("name")) if sortable else "")
        tree.column("#0", width=cols[0][2], stretch=True)
        for cid, title, width in cols[1:]:
            anchor = "w" if cid in ("pct", "folder", "cat") else "e"
            tree.heading(cid, text=title, anchor=anchor,
                         command=(lambda c=cid: self.sort_by(c)) if sortable else "")
            tree.column(cid, width=width, anchor=anchor, stretch=cid in ("folder", "pct"))
        vs = ttk.Scrollbar(parent, orient="vertical", command=tree.yview)
        tree.configure(yscrollcommand=vs.set)
        vs.pack(side="right", fill="y")
        tree.pack(fill="both", expand=True)
        return tree

    # ---------------------------------------------------------------- Scan
    def choose_folder(self):
        path = filedialog.askdirectory(title="Ordner zum Analysieren wählen")
        if path:
            self.start_scan(os.path.normpath(path))

    def start_scan(self, path):
        if not path or (self.scanner and not self.scanner.done):
            return
        if not os.path.isdir(path):
            messagebox.showerror(APP_TITLE, f"Ordner nicht gefunden:\n{path}")
            return
        self.scanner = Scanner(path)
        self.scanner.start()
        self.cancel_btn.config(state="normal")
        self.progress.start(12)
        self.poll_scan()

    def cancel_scan(self):
        if self.scanner:
            self.scanner.cancelled = True

    def poll_scan(self):
        s = self.scanner
        if not s.done:
            self.set_status(f"Scanne… {fmt_int(s.files)} Dateien, {fmt_int(s.dirs)} Ordner, "
                            f"{fmt_size(s.bytes)}  –  {s.current}")
            self.after(120, self.poll_scan)
            return
        self.progress.stop()
        self.cancel_btn.config(state="disabled")
        self.root_node = s.root
        self.history = []
        self.navigate(s.root, remember=False)
        self.fill_top_files()
        self.fill_types()
        info = (f"Fertig in {s.duration:.1f} s: {fmt_int(s.root.files)} Dateien, {fmt_size(s.root.size)}"
                + (f", {fmt_int(s.errors)} Elemente ohne Zugriff" if s.errors else "")
                + ("  (ABGEBROCHEN – Ergebnis unvollständig)" if s.cancelled else ""))
        try:
            du = shutil.disk_usage(s.root_path)
            info += f"   |   Laufwerk: {fmt_size(du.total)} gesamt, {fmt_size(du.free)} frei"
        except OSError:
            pass
        self.scan_info = info
        self.set_status(info)

    # ---------------------------------------------------------------- Navigation
    def navigate(self, node, remember=True, select=None):
        if node is None or not node.is_dir:
            return
        if remember and self.current is not None and node is not self.current:
            self.history.append(self.current)
        self.current = node
        self.update_breadcrumb()
        self.fill_list(select)
        self.schedule_redraw(0)

    def go_up(self):
        if self.current and self.current.parent:
            self.navigate(self.current.parent, select=self.current)

    def go_back(self):
        if self.history:
            self.navigate(self.history.pop(), remember=False)

    def update_breadcrumb(self):
        for w in self.crumb.winfo_children():
            w.destroy()
        chain, n = [], self.current
        while n:
            chain.append(n)
            n = n.parent
        chain.reverse()
        for i, n in enumerate(chain):
            if i:
                ttk.Label(self.crumb, text=" › ").pack(side="left")
            lbl = ttk.Label(self.crumb, text=n.name if i else n.path, cursor="hand2",
                            foreground="#1a5fb4" if n is not self.current else "")
            lbl.pack(side="left")
            lbl.bind("<Button-1>", lambda e, nn=n: self.navigate(nn))
        ttk.Label(self.crumb, text=f"   ({fmt_size(self.current.size)}, {fmt_int(self.current.files)} Dateien)",
                  foreground="#666").pack(side="left")

    # ---------------------------------------------------------------- Listen
    def sort_by(self, col):
        if self.sort_col == col:
            self.sort_rev = not self.sort_rev
        else:
            self.sort_col, self.sort_rev = col, col != "name"
        self.fill_list()

    def fill_list(self, select=None):
        t = self.tree
        t.delete(*t.get_children())
        self.list_nodes = {}
        node = self.current
        total = node.size or 1
        keyf = {"name": lambda n: n.name.lower(), "files": lambda n: n.files}.get(self.sort_col, lambda n: n.size)
        kids = sorted(node.children, key=keyf, reverse=self.sort_rev)
        limit = 3000
        sel_iid = None
        for k in kids[:limit]:
            pct = 100.0 * k.size / total
            bar = "█" * int(round(pct / 5)) or ("▏" if pct > 0 else "")
            icon = "📁 " if k.is_dir else "📄 "
            iid = t.insert("", "end", text=icon + k.name + (" ⚠" if k.error else ""),
                           values=(fmt_size(k.size), f"{bar} {pct:.1f} %".replace(".", ","),
                                   fmt_int(k.files) if k.is_dir else ""))
            self.list_nodes[iid] = k
            if k is select:
                sel_iid = iid
        if len(kids) > limit:
            t.insert("", "end", text=f"… {fmt_int(len(kids) - limit)} weitere Einträge")
        for c, label in (("name", "Name"), ("size", "Größe"), ("files", "Dateien")):
            arrow = (" ▼" if self.sort_rev else " ▲") if c == self.sort_col else ""
            t.heading("#0" if c == "name" else c, text=label + arrow)
        if sel_iid:
            t.selection_set(sel_iid)
            t.see(sel_iid)

    def fill_top_files(self):
        t = self.top_tree
        t.delete(*t.get_children())
        self.top_nodes = {}
        items = sorted(self.scanner.top_files, key=lambda x: x[0], reverse=True)
        for size, _, node in items:
            if node.parent is None and node is not self.root_node:
                continue  # gelöscht
            iid = t.insert("", "end", text="📄 " + node.name,
                           values=(fmt_size(size), os.path.dirname(node.path)))
            self.top_nodes[iid] = node

    def fill_types(self):
        t = self.type_tree
        t.delete(*t.get_children())
        total = sum(v[0] for v in self.scanner.ext_stats.values()) or 1
        for ext, (size, count) in sorted(self.scanner.ext_stats.items(), key=lambda x: x[1][0], reverse=True)[:400]:
            cat = EXT_MAP.get(ext, OTHER)[0]
            t.insert("", "end", text=ext, values=(cat, fmt_size(size), f"{100 * size / total:.1f} %".replace(".", ","),
                                                   fmt_int(count)))

    def on_list_double(self, event=None):
        node = self.list_nodes.get(self.tree.focus())
        if node is None:
            return
        if node.is_dir:
            self.navigate(node)
        else:
            self.open_path(node)

    def on_list_select(self, event=None):
        node = self.list_nodes.get(self.tree.focus())
        self.highlight(node)

    def on_top_double(self, event=None):
        node = self.top_nodes.get(self.top_tree.focus())
        if node and node.parent:
            self.nb.select(0)
            self.navigate(node.parent, select=node)

    # ---------------------------------------------------------------- Treemap zeichnen
    def schedule_redraw(self, delay=120):
        if self.redraw_job:
            self.after_cancel(self.redraw_job)
        self.redraw_job = self.after(delay, self.draw_treemap)

    def draw_placeholder(self):
        c = self.canvas
        c.delete("all")
        c.create_text(c.winfo_reqwidth() // 2 + 150, 200, text="Noch nichts gescannt.\n\n"
                      "Oben „Ordner wählen…“ oder „Laufwerk scannen“ klicken.",
                      fill="#bbbbbb", font=("Segoe UI", 12), justify="center")

    def draw_treemap(self):
        self.redraw_job = None
        if self.current is None:
            return
        c = self.canvas
        c.delete("all")
        self.hits = []
        w, h = c.winfo_width(), c.winfo_height()
        try:
            self.max_depth = max(1, min(6, int(self.depth_var.get())))
        except (tk.TclError, ValueError):
            self.max_depth = 3
        if self.current.size == 0:
            c.create_text(w / 2, h / 2, text="Dieser Ordner ist leer.", fill="#bbbbbb", font=("Segoe UI", 12))
            return
        self._layout_children(self.current, 1, 1, w - 2, h - 2, 0)

    def _layout_children(self, node, x, y, w, h, depth):
        if w < 2 or h < 2:
            return
        kids = [k for k in node.children if k.size > 0]
        if not kids:
            return
        scale = (w * h) / sum(k.size for k in kids)
        rects = squarify([k.size * scale for k in kids], x, y, w, h)
        for k, (rx, ry, rw, rh) in zip(kids, rects):
            if rw < 1.5 or rh < 1.5:
                if rw * rh < 0.5:
                    break  # Rest ist noch kleiner (absteigend sortiert)
                continue
            self._draw_node(k, rx, ry, rw, rh, depth)

    def _draw_node(self, node, x, y, w, h, depth):
        c = self.canvas
        x1, y1 = x + w, y + h
        if node.is_dir and node.children and depth < self.max_depth - 1 and w > 28 and h > 28:
            c.create_rectangle(x, y, x1, y1, fill=DIR_FRAMES[min(depth, len(DIR_FRAMES) - 1)], outline=BG)
            self.hits.append((x, y, x1, y1, node))
            label = fit_text(f"{node.name}  {fmt_size(node.size)}", w - 6, 6.0)
            if label:
                c.create_text(x + 4, y + 2, anchor="nw", text=label, fill="#ffffff", font=FONT_BOLD)
            self._layout_children(node, x + 2, y + 16, w - 4, h - 18, depth + 1)
        else:
            color = DIR_LEAF if node.is_dir else category(node.name)[1]
            c.create_rectangle(x, y, x1, y1, fill=color, outline=BG)
            self.hits.append((x, y, x1, y1, node))
            if w > 34 and h > 14:
                fg = "#111111"
                c.create_text(x + 3, y + 2, anchor="nw", text=fit_text(node.name, w - 6), fill=fg, font=FONT_SMALL)
                if h > 28:
                    c.create_text(x + 3, y + 15, anchor="nw", text=fit_text(fmt_size(node.size), w - 6),
                                  fill="#333333", font=FONT_SMALL)

    def hit(self, x, y):
        for x0, y0, x1, y1, n in reversed(self.hits):
            if x0 <= x < x1 and y0 <= y < y1:
                return n
        return None

    def rect_of(self, node):
        for x0, y0, x1, y1, n in self.hits:
            if n is node:
                return x0, y0, x1, y1
        return None

    def highlight(self, node):
        self.canvas.delete("hl")
        r = self.rect_of(node) if node else None
        if r:
            self.canvas.create_rectangle(*r, outline="#ffeb3b", width=3, tags="hl")

    def on_canvas_motion(self, e):
        node = self.hit(e.x, e.y)
        self.highlight(node)
        if node:
            pct = 100 * node.size / (self.current.size or 1)
            extra = f", {fmt_int(node.files)} Dateien" if node.is_dir else f", {category(node.name)[0]}"
            pct_s = f"{pct:.1f}".replace(".", ",")
            self.set_status(f"{node.path}   —   {fmt_size(node.size)} ({pct_s} %{extra})")

    def child_of_current(self, node):
        while node is not None and node.parent is not self.current:
            node = node.parent
        return node

    def on_canvas_click(self, e):
        node = self.child_of_current(self.hit(e.x, e.y))
        for iid, n in self.list_nodes.items():
            if n is node:
                self.tree.selection_set(iid)
                self.tree.see(iid)
                break

    def on_canvas_double(self, e):
        node = self.hit(e.x, e.y)
        if node is None:
            return
        self.navigate(node if node.is_dir else node.parent)

    def on_canvas_right(self, e):
        node = self.hit(e.x, e.y)
        if node:
            self.show_menu(e, node)

    # ---------------------------------------------------------------- Kontextmenü & Aktionen
    def on_tree_right(self, e, tree, mapping):
        iid = tree.identify_row(e.y)
        if iid:
            tree.selection_set(iid)
            tree.focus(iid)
            node = mapping.get(iid)
            if node:
                self.show_menu(e, node)

    def show_menu(self, e, node):
        m = self.menu
        m.delete(0, "end")
        if node.is_dir:
            m.add_command(label="Hineinzoomen", command=lambda: self.navigate(node))
        m.add_command(label="Öffnen", command=lambda: self.open_path(node))
        m.add_command(label="Im Explorer anzeigen", command=lambda: self.reveal(node))
        m.add_command(label="Pfad kopieren", command=lambda: self.copy_path(node))
        m.add_separator()
        m.add_command(label="In den Papierkorb verschieben…", command=lambda: self.delete_node(node))
        m.tk_popup(e.x_root, e.y_root)

    def open_path(self, node):
        try:
            os.startfile(node.path)
        except OSError as ex:
            messagebox.showerror(APP_TITLE, str(ex))

    def reveal(self, node):
        subprocess.Popen(f'explorer /select,"{node.path}"')

    def copy_path(self, node):
        self.clipboard_clear()
        self.clipboard_append(node.path)
        self.set_status(f"Pfad kopiert: {node.path}")

    def delete_node(self, node):
        if node is self.root_node:
            messagebox.showwarning(APP_TITLE, "Der gescannte Hauptordner kann hier nicht gelöscht werden.")
            return
        kind = "den Ordner" if node.is_dir else "die Datei"
        if not messagebox.askyesno(APP_TITLE, f"Soll {kind}\n\n{node.path}\n\n({fmt_size(node.size)}) "
                                   f"in den Papierkorb verschoben werden?", icon="warning"):
            return
        if not move_to_recycle_bin(node.path):
            messagebox.showerror(APP_TITLE, "Verschieben in den Papierkorb fehlgeschlagen oder abgebrochen.")
            return
        # Baum aktualisieren
        parent = node.parent
        parent.children.remove(node)
        p = parent
        while p:
            p.size -= node.size
            p.files -= node.files
            p = p.parent
        stack = [node]
        while stack:  # Dateityp-Statistik anpassen
            n = stack.pop()
            n.parent = None
            if n.is_dir:
                stack.extend(n.children)
            else:
                st = self.scanner.ext_stats.get(os.path.splitext(n.name)[1].lower() or "(ohne)")
                if st:
                    st[0] -= n.size
                    st[1] -= 1
        cur = self.current
        while cur is not None and cur is not node and cur.parent is not None:
            cur = cur.parent
        if cur is node:  # aktueller Ordner wurde gelöscht
            self.history = []
            self.navigate(parent, remember=False)
        else:
            self.history = [h for h in self.history if h.parent is not None or h is self.root_node]
            self.navigate(self.current, remember=False)
        self.fill_top_files()
        self.fill_types()
        self.set_status(f"In den Papierkorb verschoben: {node.path} ({fmt_size(node.size)} freigegeben)")

    def set_status(self, text):
        self.status.config(text=text or getattr(self, "scan_info", ""))


def main():
    try:
        ctypes.windll.shcore.SetProcessDpiAwareness(1)
    except Exception:
        pass
    app = App(sys.argv[1] if len(sys.argv) > 1 else None)
    app.mainloop()


if __name__ == "__main__":
    main()
