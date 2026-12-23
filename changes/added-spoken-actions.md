- Modules can declare which actions people may ask for in words. The server
  checks the phrases, fields and screens at startup. The first declarations
  cover opening or adding a customer and listing leads.
  Mounted products now apply each mounted module's `[gates]`. If your product
  also calls `gate_actions` for the same action, remove that call or startup
  will fail with `registry.gated_twice`.
