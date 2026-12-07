# Patched third-party crates

- `sysinfo/` — sysinfo 0.38.4 (MIT, unchanged except one function).
  Arti's memory-quota code depends on it, and 0.38.4 does not compile for
  iOS: `open_files` calls `proc_pidinfo`, which iOS does not have. The
  patch makes it return `None` on iOS. Drop this copy once Arti moves to a
  sysinfo release that builds for iOS.
