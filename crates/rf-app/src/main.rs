#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// mimalloc (the owner, 2026-12-19): listing, sorting and searching 100 000 names make many small allocations, which it serves faster
// than the Windows heap. Only this program: the Open/Save DLL (rf-dialog) runs inside other programs and keeps their allocator.
#[global_allocator]
static ALLOC: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    rf_app::main();
}
