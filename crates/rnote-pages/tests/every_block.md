---
tags: [a]
---
%% hidden %%

A **paragraph** with *each* ~~kind~~ of ==style==, `code`, [a link](https://example.org), [[#Tables]], [[#Gone]], [[Other|that one]] and $x^2$.[^1]
The next line.<br>After H<sub>2</sub>O and x<sup>2</sup>, <u>under</u>. #tag ^block

[^1]: A footnote with **style**[^2] and

    a second paragraph.
[^2]: One more.

# Math

$$
T_{\text{burst}} = \max\left( \frac{n s}{k b}, \binom{n}{k} \right) + \int_0^\tau \lambda(t)\, dt
$$

$$\begin{aligned} a &= b + c \\ &= \sum_{i=0}^{\infty} x_i \end{aligned}$$

$$f(x) = \begin{cases} 1 & \text{if } x > 0 \\ 0 & \text{otherwise} \end{cases} \begin{vmatrix} 1 & 2 \\ 3 \end{vmatrix}$$

$$\hat{x} \bar{x} \overline{xy} \underline{x} \vec{v} \tilde{x} \dot{x} \ddot{x} \mathbb{R} \mathbf{A} \mathcal{L} \mathsf{a} \mathtt{b} \mathit{c} \sqrt[3]{x} \lim_{n \to \infty} \int\limits_a^b \sum\nolimits_a \unknown f' _a^b {}^c \left. x \right| \quad \$ * ()$$

```math
\frac{1}{2}
```

> [!note] A title with *style*
> Words.

> [!warning]-
> No title.
>
> > [!own]
> > - nested

> A quote.

## Tables

| Run | Ranks | Written |
|---|---:|:--:|
| Baseline | 512 | `x` |
| Short |

| Name | What it does in a long sentence of words | Another long column with many words in it |
|---|---|---|
| a | It does this and that and then it does some more of the same thing | More words that go on |

```rust
fn main() {}
```

    code with no fence

```query
all
```

```mermaid
a
```

```secret
x
```

```typst
#rect[Typst *here* $x^2$]
```

- [x] done
- [ ] open
  - nested
- no task

1. one
2. two

   - inner

7) seven

![[dot.svg]]

![Words](dot.svg) ![[dot.svg|300]]

A small ![](dot.svg) in a line.

![[x.pdf#hl-1]]

```list
```

```text
```

<!-- hidden -->

<div style="page-break-after: always;"></div>

###### After the break

---

End
