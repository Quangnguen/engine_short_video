# mintube-engine

Composition (typography-first high IR) → Scene (render-ready low IR) → video / Rive.
Public interface = the Composition DSL. See design spec:
`projects/mintube/docs/superpowers/specs/2026-07-21-composition-to-video-engine-design.md`.

Crates: `expr` (parametric eval + mulberry32) · `ir` (Composition superset + Scene subset).
