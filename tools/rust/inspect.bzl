# This defines a small rule that requests a Rust toolchain and writes its
# selected tools and libraries into a report. It doesn’t compile any Rust.
def _inspect_impl(ctx):
  rust = ctx.toolchains["@rules_rust//rust:toolchain"]

  lines = [
    "exec_triple=" + rust.exec_triple.str,
    "target_triple=" + rust.target_triple.str,
    "rustc=" + rust.rustc.path,
    "rustdoc=" + rust.rust_doc.path,
    "cargo=" + rust.cargo.path,
    "rustfmt=" + rust.rustfmt.path,
    "clippy=" + rust.clippy_driver.path,
    "standard_library:",
  ]

  lines.extend([
    file.path
    for file in rust.rust_std.to_list()
  ])

  output = ctx.actions.declare_file(ctx.label.name + ".txt")
  ctx.actions.write(output, "\n".join(lines) + "\n")

  return [DefaultInfo(files = depset([output]))]

inspect_rust = rule(
  implementation = _inspect_impl,
  toolchains = ["@rules_rust//rust:toolchain"],
)
