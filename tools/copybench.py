"""Measures ways of copying on real drives, to choose DS Explorer's copy method by drive kind.

    python tools/copybench.py <source folder> <destination folder> [--big-mb 1024] [--small 2000] [--rounds 2]

Makes a test set in <source folder>\\dsx-bench-src (one big file and many small ones), then copies it to
<destination folder>\\dsx-bench-dst with each method, deleting the copy after each run. Every time includes flushing
the destination (the data is on the drive, safe to remove), so buffered and unbuffered copies compare fairly.
Big-file methods:
  copyfile        CopyFileExW, buffered (what the engine does today)
  copyfile-nobuf  CopyFileExW with COPY_FILE_NO_BUFFERING
  pipe-Nmb        unbuffered reads on one thread, unbuffered N MB writes on another, destination sized first
Small files: CopyFileExW with 1, 2 and 4 threads (the engine uses 1 for USB sticks and hard disks).
"""
import argparse, ctypes, os, queue, shutil, sys, threading, time
from ctypes import wintypes as W

k32 = ctypes.WinDLL("kernel32", use_last_error=True)
k32.CreateFileW.restype = W.HANDLE
k32.CreateFileW.argtypes = [W.LPCWSTR, W.DWORD, W.DWORD, W.LPVOID, W.DWORD, W.DWORD, W.HANDLE]
k32.ReadFile.argtypes = [W.HANDLE, W.LPVOID, W.DWORD, ctypes.POINTER(W.DWORD), W.LPVOID]
k32.WriteFile.argtypes = [W.HANDLE, W.LPCVOID, W.DWORD, ctypes.POINTER(W.DWORD), W.LPVOID]
k32.CloseHandle.argtypes = [W.HANDLE]
k32.FlushFileBuffers.argtypes = [W.HANDLE]
k32.SetFilePointerEx.argtypes = [W.HANDLE, ctypes.c_longlong, ctypes.POINTER(ctypes.c_longlong), W.DWORD]
k32.SetEndOfFile.argtypes = [W.HANDLE]
k32.VirtualAlloc.restype = W.LPVOID
k32.VirtualAlloc.argtypes = [W.LPVOID, ctypes.c_size_t, W.DWORD, W.DWORD]
k32.CopyFileExW.argtypes = [W.LPCWSTR, W.LPCWSTR, W.LPVOID, W.LPVOID, ctypes.POINTER(W.BOOL), W.DWORD]
k32.SetFileInformationByHandle.argtypes = [W.HANDLE, ctypes.c_int, W.LPVOID, W.DWORD]

GENERIC_READ, GENERIC_WRITE = 0x80000000, 0x40000000
FILE_SHARE_READ = 1
OPEN_EXISTING, CREATE_ALWAYS = 3, 2
NO_BUFFERING, SEQUENTIAL = 0x20000000, 0x08000000
COPY_FILE_NO_BUFFERING = 0x1000
INVALID = W.HANDLE(-1).value
SECTOR = 4096


def check(ok, what):
    if not ok:
        raise OSError(ctypes.get_last_error(), what)


def open_file(path, write, flags):
    h = k32.CreateFileW(path, GENERIC_WRITE if write else GENERIC_READ, 0 if write else FILE_SHARE_READ, None,
                        CREATE_ALWAYS if write else OPEN_EXISTING, flags, None)
    check(h != INVALID, f"open {path}")
    return h


def flush(path):
    h = k32.CreateFileW(path, GENERIC_WRITE, FILE_SHARE_READ, None, OPEN_EXISTING, 0, None)
    check(h != INVALID, f"open for flush {path}")
    check(k32.FlushFileBuffers(h), "flush")
    k32.CloseHandle(h)


def flush_volume(folder):
    """Everything written to the destination's drive reaches it (needs no admin for removable drives; else per file)."""
    drive = os.path.splitdrive(os.path.abspath(folder))[0]
    h = k32.CreateFileW("\\\\.\\" + drive, GENERIC_WRITE, 3, None, OPEN_EXISTING, 0, None)
    if h == INVALID:
        return False
    k32.FlushFileBuffers(h)
    k32.CloseHandle(h)
    return True


def copyfile(src, dst, flags=0):
    check(k32.CopyFileExW(src, dst, None, None, None, flags), f"copy {src}")


def pipe_copy(src, dst, chunk):
    """Reader thread and writer thread, unbuffered, `chunk` bytes per write, destination sized first."""
    size = os.path.getsize(src)
    nbuf = 3
    bufs = [k32.VirtualAlloc(None, chunk, 0x3000, 0x04) for _ in range(nbuf)]
    free, full = queue.Queue(), queue.Queue()
    for b in bufs:
        free.put(b)
    hs = open_file(src, False, NO_BUFFERING | SEQUENTIAL)
    hd = open_file(dst, True, NO_BUFFERING)
    aligned = (size + SECTOR - 1) // SECTOR * SECTOR
    check(k32.SetFilePointerEx(hd, aligned, None, 0) and k32.SetEndOfFile(hd), "size")
    check(k32.SetFilePointerEx(hd, 0, None, 0), "seek")
    err = []

    def reader():
        try:
            left = aligned
            while left > 0:
                b = free.get()
                n = W.DWORD()
                want = min(chunk, left)
                check(k32.ReadFile(hs, b, want, ctypes.byref(n), None), "read")
                full.put((b, want))
                left -= want
        except Exception as e:  # noqa
            err.append(e)
        full.put(None)

    t = threading.Thread(target=reader)
    t.start()
    while True:
        item = full.get()
        if item is None:
            break
        b, n = item
        w = W.DWORD()
        check(k32.WriteFile(hd, b, n, ctypes.byref(w), None), "write")
        free.put(b)
    t.join()
    if err:
        raise err[0]

    class EOF(ctypes.Structure):
        _fields_ = [("EndOfFile", ctypes.c_longlong)]
    e = EOF(size)
    check(k32.SetFileInformationByHandle(hd, 6, ctypes.byref(e), ctypes.sizeof(e)), "true size")  # FileEndOfFileInfo
    check(k32.FlushFileBuffers(hd), "flush")
    k32.CloseHandle(hd)
    k32.CloseHandle(hs)


def make_set(src_root, big_mb, small):
    os.makedirs(src_root, exist_ok=True)
    big = os.path.join(src_root, "big.bin")
    if not os.path.exists(big) or os.path.getsize(big) != big_mb << 20:
        block = os.urandom(8 << 20)
        with open(big, "wb") as f:
            for _ in range(big_mb // 8):
                f.write(block)
    sd = os.path.join(src_root, "small")
    if not os.path.isdir(sd) or len(os.listdir(sd)) != small:
        shutil.rmtree(sd, ignore_errors=True)
        os.makedirs(sd)
        import random
        rnd = random.Random(7)
        for i in range(small):
            n = rnd.choice([1, 2, 4, 8, 16, 32, 64, 128]) << 10  # 1-128 KB, like documents, code, photos' thumbnails
            with open(os.path.join(sd, f"f{i:05}.dat"), "wb") as f:
                f.write(os.urandom(n))
    return big, sd


def timed(fn):
    t = time.perf_counter()
    fn()
    return time.perf_counter() - t


def run_small(files, dst_dir, threads):
    os.makedirs(dst_dir)
    it = iter(files)
    lock = threading.Lock()
    err = []

    def work():
        while True:
            with lock:
                f = next(it, None)
            if f is None:
                return
            try:
                copyfile(f, os.path.join(dst_dir, os.path.basename(f)))
            except Exception as e:  # noqa
                err.append(e)
                return

    ts = [threading.Thread(target=work) for _ in range(threads)]
    for t in ts:
        t.start()
    for t in ts:
        t.join()
    if err:
        raise err[0]
    copied = time.perf_counter()
    if not flush_volume(dst_dir):
        # (no volume handle without admin on a fixed disk: each file, 8 at a time)
        names = [os.path.join(dst_dir, f) for f in os.listdir(dst_dir)]
        fl = [threading.Thread(target=lambda part=names[i::8]: [flush(n) for n in part]) for i in range(8)]
        for t in fl:
            t.start()
        for t in fl:
            t.join()
    return copied


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("src")
    ap.add_argument("dst")
    ap.add_argument("--big-mb", type=int, default=1024)
    ap.add_argument("--small", type=int, default=2000)
    ap.add_argument("--rounds", type=int, default=2)
    ap.add_argument("--only", choices=["big", "small"], default=None)
    a = ap.parse_args()
    src_root = os.path.join(a.src, "dsx-bench-src")
    dst_root = os.path.join(a.dst, "dsx-bench-dst")
    big, sd = make_set(src_root, a.big_mb, a.small)
    files = sorted(os.path.join(sd, f) for f in os.listdir(sd))
    small_mb = sum(os.path.getsize(f) for f in files) / 2**20
    # (only ever its own folder: one already there, whatever it holds, stops the run instead of being replaced)
    if os.path.exists(dst_root):
        sys.exit(f"{dst_root} already exists: move or rename it first; nothing was touched")
    os.makedirs(dst_root)
    print(f"source {src_root}  destination {dst_root}")
    print(f"big file {a.big_mb} MB; {len(files)} small files, {small_mb:.0f} MB; best of {a.rounds}; times include the flush to the drive")
    results = {}
    if a.only != "small":
        target = os.path.join(dst_root, "big.bin")

        def big_case(name, fn):
            best = None
            for _ in range(a.rounds):
                if os.path.exists(target):
                    os.remove(target)
                s = timed(fn)
                best = s if best is None else min(best, s)
            results[name] = best
            print(f"  big  {name:16} {best:7.2f} s  {a.big_mb / best:8.1f} MB/s", flush=True)
            os.remove(target)

        big_case("copyfile", lambda: (copyfile(big, target), flush(target)))
        big_case("copyfile-nobuf", lambda: (copyfile(big, target, COPY_FILE_NO_BUFFERING), flush(target)))
        for mb in (4, 16, 64):
            big_case(f"pipe-{mb}mb", lambda mb=mb: pipe_copy(big, target, mb << 20))
    if a.only != "big":
        for th in (1, 2, 4, 8):
            best = None
            for r in range(a.rounds):
                d = os.path.join(dst_root, f"small-{th}-{r}")
                t0 = time.perf_counter()
                copied = run_small(files, d, th)
                s = (copied - t0, time.perf_counter() - t0)
                best = s if best is None or s[1] < best[1] else best
                shutil.rmtree(d, ignore_errors=True)
            print(f"  small {th} thread(s)    copy {best[0]:6.2f} s  +flush {best[1]:6.2f} s  {len(files) / best[1]:6.0f} files/s  {small_mb / best[1]:6.1f} MB/s", flush=True)
    shutil.rmtree(dst_root, ignore_errors=True)


if __name__ == "__main__":
    main()
