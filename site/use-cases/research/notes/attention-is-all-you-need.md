---
title: Attention Is All You Need
tags: [paper, transformers]
aliases: [Transformer paper]
---
# Attention Is All You Need

**Vaswani et al., 2017 · NeurIPS** · [paper](https://arxiv.org/abs/1706.03762)

## Why it matters
Replaced recurrence with [[self-attention]]. The encoder-decoder shape is still what most systems I read are built on.

## Claims to check
- [x] Multi-head attention is doing more than ensembling
- [ ] Positional encoding ablation
- [ ] Compare adapter cost with [[LoRA]]

## Quotes
> Attention is all you need.

## Open questions
What changes when the sequence is a table row rather than a sentence?

Related: [[Research reading list]] · [[Scaling laws]]
