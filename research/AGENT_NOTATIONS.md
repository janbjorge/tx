# Notations and small languages for agents

Findings from papers and practitioner reports on how language models
write a notation that is not in their training data. The search covered
arXiv and the open web on 2026-12-10. This file states findings only.
It adds to [EDIT_INTERFACES.md](EDIT_INTERFACES.md) and does not repeat it.

## 1. A new syntax fails first, and a short reference repairs most of it

Source: [Cangjie study][cangjie] (arXiv 2603.14501), 248 tasks, six
models above 200B parameters.

- **[R]** Without help, five of six models scored under 7% Pass@1.
  GPT-5 scored 4.8%. The code failed at the compiler, not at the tests.
- **[R]** About 83% of the failed samples used foreign syntax: Python,
  Rust, Java, or Swift constructs that the compiler rejects.
- **[R]** A syntax reference of 2,146 tokens raised each model by 22 to
  46 points. GPT-5 went from 4.8% to 50.4%. It cut foreign-syntax
  failures to about 28% to 30%.
- **[R]** Retrieval over documentation or code helped less and left 56%
  to 61% foreign-syntax failures. The authors conclude that retrieved
  text does not override the syntax that a model already expects.
- **[R]** An agent loop with the compiler gave the highest pass rate at
  10 to 120 times the token cost of one prompt.
- **[R]** A Python reference solution in the prompt can hurt. GPT-5 fell
  from 64.0% to 44.5% on one subset, because it copied Python idioms.

Sources: [grammar prompting][grammar] (arXiv 2305.19234),
[minimal grammars][minimal] (EMNLP 2026).

- **[R]** A full BNF grammar before the examples gave no improvement.
  A minimal grammar for each example did.
- **[R]** Predicted minimal grammars raised GPT-5.5 from 51.4% to 94.3%
  on SMCalFlow, with in-context learning only.

Source: [kUML benchmark][kuml], 50 tasks, one sample for each cell.

- **[R]** With a primer of about 150 to 300 tokens and one worked
  example, first attempts were valid in 78% (Claude Sonnet 5), 86%
  (GPT-4o), 52% (Gemini 2.5 Flash), and 58% (Gemini 2.5 Pro) of tasks.
- **[R]** After at most three repairs, the rates were 98%, 96%, 74%, and
  70%. The larger Gemini model was not better than the smaller one.

## 2. Formats near the training data win, and compact formats lose accuracy

Source: [aider on unified diffs][aider].

- **[R]** The stated principles are: familiar, simple, high level, and
  flexible. Simple means no escapes and no line numbers or line counts.
- **[R]** Unified diffs raised GPT-4 Turbo from 20% to 61% on a
  refactoring benchmark. The author reports that the model handles
  source line numbers badly in each format that he measured.

Sources: [Diff-XYZ][diffxyz] (arXiv 2510.12487),
[Notation Matters][notation] (arXiv 2605.29676),
[TOON study][toon] (arXiv 2601.12014), [SimPy][simpy] (arXiv 2404.16333),
[minification][minify].

- **[R]** On 1,000 real edits, search and replace was the best format
  for strong models. Small open models were weak in every format.
  To generate a diff needed more capability than to apply one.
- **[R]** Two token-saving data notations saved up to 18% and 27% of
  tokens. Accuracy fell by up to 9 and 14 points. With compressed
  output, parallel tool calls fell to near zero for most models.
  On multi-turn tasks, failed parses caused more turns, and total
  tokens rose by 8% to 11% for some models.
- **[R]** A compact output notation that only the prompt enforced had
  31% to 42% lower structural correctness than JSON, XML, or YAML.
- **[R]** A token-saving Python grammar saved 10.4% (GPT-4) and 13.5%
  (CodeLlama) of tokens. The models needed fine-tuning on a full dataset
  to use it.
- **[R]** Minified source in an agent cut input tokens by 42%. The
  resolution rate fell from 50.0% to 38.0%.

Source: [mini-SWE-agent][mini].

- **[R]** The SWE-bench Verified comparison of models uses a shell only.
  The agent edits with `sed` and heredocs. It has no edit tool.
- **[U]** The top score in that setup is 76.8%.

## 3. Code is the medium for composition

Sources: [programmatic tool calling][ptc] (arXiv 2608.06370),
[CodeAct][codeact] (arXiv 2402.01030), [InfoQ report][infoq].

- **[R]** Tool calls written as Python matched or exceeded JSON tool
  calls in 11 of 14 models. All five Anthropic models were in that group.
- **[R]** Older models failed on the `\n` encoding in scripts. The token
  cost of a script was higher below about 26 calls and lower above.
- **[R]** The paper cites CodeAct for up to 20% higher success and 30%
  fewer turns on multi-tool tasks.
- **[R]** For single calls, JSON was the best format for five of nine
  closed models and for no open model. The CodeAct authors attribute
  this to training on JSON calls.
- **[R]** One practitioner method embeds the notation in a mainstream
  host language and selects the host by its share of public code.
  It uses named parameters, a compiler as the check, a repair loop of
  three attempts, and a tool that returns examples on request.

## 4. Strict checks help when the error carries the repair

Sources: [kUML benchmark][kuml], [Tech Debtor report][debtor],
[Fowler][fowler], [Anthropic on tools][tools],
[format restrictions][speak] (arXiv 2408.02442).

- **[R]** Two permissive diagram notations accepted a misspelled name
  with exit code 0 and drew a phantom class. The strict notation
  rejected it.
- **[R]** The permissive notations validated in 90% to 100% of first
  attempts. The strict notation had better structural fidelity for
  Claude (45.3% against 37.9% and 37.4%) and GPT-4o. It had worse
  fidelity for both Gemini models.
- **[R]** One language author reports that the check loop mattered more
  than the grammar. An error that contained the replacement syntax
  worked for the model with no change.
- **[R]** The same author reports that a generic hint moved a caught
  error to an uncaught one. He also broke his rule of one spelling in
  the first week, for his own convenience.
- **[R]** A small notation responds well to a few examples and comes
  with a deterministic validator. The advantage holds while the notation
  stays small.
- **[R]** Vendor guidance tells tool authors to merge steps that agents
  chain frequently into one tool.
- **[U]** The same guidance says an error must state what to change.
- **[R]** Format restrictions lowered reasoning accuracy. Field order
  mattered: one model always put the answer before the reason in JSON
  mode, and then gave answers without reasoning.

## 5. Edit tools that address text instead of echoing it

Sources: [Mouse][mouse], [CodeStruct][codestruct] (arXiv 2604.05407),
[SWE-Edit][sweedit] (arXiv 2604.26102).

- **[R]** Mouse gives ten tools: line inserts and deletes, literal
  replacement, bulk operations, and relocation. Edits are staged, with
  explicit save and cancel. The implementation is proprietary.
- **[R]** In three preregistered studies (67 paired trials) against the
  replace-string tool of one host, first-try correctness was 56% against
  0%. The baseline cost 58% more and took 3.6 times longer on tasks it
  completed. One success-rate hypothesis was not significant (76%
  against 52%, p = 0.146).
- **[R]** The authors sell the tool and designed the tasks to stress it.
  They list task selection and the single baseline as limits.
- **[R]** CodeStruct addresses code by named entities, such as
  `file.py::Class::method`. On SWE-bench Verified, it raised Pass@1 by
  1.2 to 5.0 points and cut tokens by 12% to 38% for most models.
  A weak model gained 20.8 points.
- **[R]** SWE-Edit calls find and replace error-prone. Its baseline edit
  success was 93.4%. Separate view and edit subagents raised the
  resolved rate by 2.1 points and cut cost by 17.9%.

## 6. What the findings imply for a strict edit notation

- **[I]** A notation that looks like a known language attracts the
  idioms of that language. For brace groups with named lines, the likely
  foreign forms are quotes around text, `=` or `:` after a name, commas,
  and semicolons.
- **[I]** A short syntax reference with worked examples is the cheapest
  teaching method in these studies. Long documentation and retrieval
  did worse for syntax.
- **[I]** First-attempt validity for a new notation was 52% to 86% in
  the closest study. It depended on the model family more than on the
  model size. A single threshold for all models can hide this.
- **[I]** Strict rejection is supported when the message contains the
  accepted form. A permissive parser hides errors.
- **[I]** Token savings from compact notation did not survive the loss
  of accuracy in any study here, unless the model was trained on the
  notation.
- **[I]** The evidence favours code for composition and formats near
  the training data for single calls. A notation with no loops competes
  at the level of single calls.
- **[I]** Field order can change what a model writes. A statement form
  should not assume that order is neutral.
- **[I]** Named scopes are how the tree-based tools solve a name that
  occurs two or more times in a file.

Gaps in what the search found:

- **[I]** No study tests a strict, line-oriented edit notation with one
  spelling for each meaning.
- **[I]** No study compares a new edit notation with a library in a
  trained language on the same primitives.
- **[I]** The closest edit-tool study is from the vendor of the tool.

[cangjie]: https://arxiv.org/abs/2603.14501
[grammar]: https://arxiv.org/abs/2305.19234
[minimal]: https://doi.org/10.18653/2026.emnlp-main.1435
[kuml]: https://docs.kuml.dev/kuml/reference/llm-benchmark.html
[aider]: https://aider.chat/docs/unified-diffs.html
[diffxyz]: https://arxiv.org/abs/2510.12487
[notation]: https://arxiv.org/abs/2605.29676
[toon]: https://arxiv.org/abs/2601.12014
[simpy]: https://arxiv.org/abs/2404.16333
[minify]: https://dl.acm.org/doi/pdf/10.1145/3794763.3798174
[mini]: https://www.swebench.com/verified
[ptc]: https://arxiv.org/abs/2608.06370
[codeact]: https://arxiv.org/abs/2402.01030
[infoq]: https://www.infoq.com/articles/next-dsl-author-language-model/
[debtor]: https://techdebtor.io/posts/designing-a-language-for-a-machine-to-write/
[fowler]: https://martinfowler.com/articles/llm-and-dsls.html
[tools]: https://www.anthropic.com/research/writing-tools-for-agents
[speak]: https://arxiv.org/abs/2408.02442
[mouse]: https://hic-ai.com/papers/mouse-paper-v13.pdf
[codestruct]: https://arxiv.org/abs/2604.05407
[sweedit]: https://arxiv.org/abs/2604.26102
