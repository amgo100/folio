# The physics component

The physics component gives a document the constants of physics by name,
and the units beyond SI that physics lessons use. A photon's energy:

```fol
A photon of frequency $f$ carries the energy $E = constant("h", show: "symbol") f$,
where #constant("h", show: "both", digits: 3).
```

The notes show *E = hf*, where *h = 6.63 × 10⁻³⁴ J s*. Each number keeps
the decimal marker of the text's language, and a screen reader hears the
constant's name, *Planck constant*, before its value.

The example on this page is in [`examples/physics`](examples/physics/):
[`notes`](examples/physics/notes/) (notes on photons). The full rules are
in [SPEC §13.6](../SPEC.md#136-physics) and, for quantities,
[SPEC §8.1](../SPEC.md#81-input).

## Using the component

The component comes with Folio, but a project uses it only when its
`folio.toml` declares it:

```toml
[components]
physics = {}
units = {}
```

Its constants and units are quantities, so the project declares the
`units` component beside it.

## Constants

`constant("name")` writes a constant as a quantity. It works in text, as
`#constant(..)`, and in maths, as `constant(..)`:

| You write | You get |
| --- | --- |
| `constant("c", digits: 3)` | 3.00 × 10⁸ m s⁻¹ |
| `constant("g", show: "symbol")` | *g* |
| `constant("g", show: "both")` | *g* = 9.81 m s⁻² |

`show` is `"value"` (the default), `"symbol"` or `"both"`. `digits` rounds
the value to that many significant figures, as it does for `qty`.

| Name | Constant | Value |
| --- | --- | --- |
| `c` | speed of light in vacuum | 2.997 924 58 × 10⁸ m s⁻¹ |
| `g` | acceleration of free fall | 9.81 m s⁻² |
| `G` | gravitational constant | 6.674 30 × 10⁻¹¹ N m² kg⁻² |
| `e` | elementary charge | 1.602 176 634 × 10⁻¹⁹ C |
| `h` | Planck constant | 6.626 070 15 × 10⁻³⁴ J s |
| `N_A` | Avogadro constant | 6.022 140 76 × 10²³ mol⁻¹ |
| `k_B` | Boltzmann constant | 1.380 649 × 10⁻²³ J K⁻¹ |
| `R` | molar gas constant | 8.314 462 618 153 24 J mol⁻¹ K⁻¹ |
| `sigma` | Stefan–Boltzmann constant | 5.670 374 419 × 10⁻⁸ W m⁻² K⁻⁴ |
| `epsilon_0` | permittivity of free space | 8.854 187 8128 × 10⁻¹² F m⁻¹ |
| `mu_0` | permeability of free space | 1.256 637 062 12 × 10⁻⁶ H m⁻¹ |
| `m_e` | electron rest mass | 9.109 383 7015 × 10⁻³¹ kg |
| `m_p` | proton rest mass | 1.672 621 923 69 × 10⁻²⁷ kg |
| `m_n` | neutron rest mass | 1.674 927 498 04 × 10⁻²⁷ kg |
| `u` | atomic mass unit | 1.660 539 066 60 × 10⁻²⁷ kg |

The values are CODATA 2018's, and `g` is the value A-level data sheets
give. A name with `_` shows its subscript upright: `N_A` is *N*<sub>A</sub>.
A name the project does not have is an error, and its hint names the
closest one.

## Units

The component adds these units, which `qty` and `unit` read as they read
SI units:

| Symbol | Unit | Also written |
| --- | --- | --- |
| `ly` | light-year | `lightyear` |
| `pc` | parsec | `parsec` |
| `AU` | astronomical unit | |
| `atm` | atmosphere | |
| `bar` | bar | |
| `kWh` | kilowatt-hour | |

```fol
The nearest star is $qty(4.24, "ly")$ away, or $qty(1.30, "pc")$.
```

The electronvolt (`eV`), the atomic mass unit (`u`), the minute, the hour
and the ångström come with Folio itself and need no component. Speech
says each unit in English or Polish, by number: *4.24 light-years*, or
*4,24 roku świetlnego* in Polish.

A package can add constants and units of its own in its
`folio-package.toml` (SPEC §3.2).
