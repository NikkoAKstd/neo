# Asking your documents

Drop PDFs or notes into a project and ask your question: the agent searches the documents, answers, and cites the page. A click on the citation opens the PDF at that page.

![An answer drawn from the project's documents, each source linking to its page](assets/screenshots/web/chat-citations-en.png)

By default nothing leaves for the search: no index to build, no service to connect. Only the passages found are given to the model you chose, as with any file the agent reads.

## Adding documents

1. Open **Projects** and choose your project. For a project that only lives in neo, create it with "A folder managed by Neo".
2. Drag your files into the **Documents** area, or click *Add documents*.
3. Start a conversation in that project and ask your question.

![Documents dropped into a project](assets/screenshots/web/project-documents-en.png)

The files go into the project's `documents` subfolder. You can also put them there another way (Files page, `git`, a copy on the server): the agent searches the **whole** working folder, not only that subfolder.

The Documents area appears when the [isolated tools](administration/isolated-tools.md) are running and neo can open the project's folder: a folder managed by neo, a shared workspace, or a [declared folder of the machine](administration/host-folders.md). In a folder declared read-only, adding is refused: put the files on the machine itself.

## In the terminal and in the editor

The same search works with `neo` and in [your editor](editors.md), on the folder you are working in. Simply ask:

```
> What do my documents say about the notice period?
```

## What is read

| | |
|---|---|
| **Formats** | PDF, Word (`.docx`), Excel (`.xlsx`), PowerPoint (`.pptx`), EPUB, CSV, notes (`.md`, `.markdown`, `.txt`, `.rst`, `.org`) |
| **Citation** | the page of a PDF, the slide, the sheet or the chapter; for a note, the file name |
| **Size of a document** | 32 MiB, 3,000 pages, 8 MiB of text; through the browser, 10 MiB per uploaded file |
| **Number** | 1,000 documents per search; beyond that, the agent has to target a subfolder |
| **Left out** | hidden folders, `node_modules`, `target`, `vendor`, `dist` and Python environments |

The search is on **words**: accents, capitals, plurals and common endings in French and English are ignored. It does not know synonyms; the agent rephrases when a first try finds nothing, and you can add a [search by meaning](#search-by-meaning).

## Search by meaning

Looking for "time off" does not find a page about "annual leave". With this option, off by default, neo **also** looks for what means the same as the question. The words stay: both rankings are merged, and an exact name or number is still found first. Citations do not change.

It needs an **embedding model**, which turns a text into numbers that can be compared. Any provider with an OpenAI-compatible `/v1/embeddings` address will do. An administrator turns it on.

### Everything on your machine, with Ollama

1. Get the model: `ollama pull bge-m3`.
2. In `config.yaml`:

   ```yaml
   providers:
     local:
       kind: openai-compatible
       base_url: http://127.0.0.1:11434/v1
       api_key_env: ""
   semantic:
     enabled: true
     provider: local
     model: bge-m3
   ```
3. Restart neo. *Settings › System* shows the index, and pauses it.

![Settings, System: the model, what is indexed and the pause button](assets/screenshots/web/semantic-en.png)

### With a model on another machine

**All the text of the documents searched is sent to that machine**, not only the passages found. neo asks you to confirm it: write the machine's name again in `semantic.send_to`. Until it is the one of the provider's address, nothing leaves, and searches go by words. This holds for any address other than `localhost`, even in your own network.

```yaml
semantic:
  enabled: true
  provider: mistral
  model: mistral-embed
  send_to: api.mistral.ai
  usd_per_million: 0.1      # for the spending; the provider's price
```

The secrets neo knows are masked before sending.

### What happens then

- **The index is made in the background**, folder by folder, from the first search in a folder. Until a document is in it, it is searched by words, and the result says so.
- **It follows your files**: every ten minutes, and at each search that meets a new document. Only the passages that changed are sent again. A deleted document leaves the index at the next pass. So do the documents only a deleted conversation or account led to, and the folders nobody searched for 30 days.
- **Rights come first**: a search only compares the documents that its conversation may read.
- **The model is down, slow or changed?** The words answer, and the result says that the meaning was not used. A change of model makes the index again.
- **Spending** appears with the rest, under the model's name followed by "(search by meaning)". The index stops at `max_tokens_per_day` and goes on the next day.
- **Backups** leave the index out, and say so: neo makes it again. Turning the option off erases it at the next start.
- Conversations and memory are still searched by words, and so are documents in a terminal or an editor that works on your own machine.

All the settings: [`semantic`](config/agents.md#semantic--search-by-meaning).

### What to expect

Measured on neo's own documentation: 144 documents, 69 questions in English and French. The figure is how often the right passage is among the 8 given to the agent, by words alone, then with the meaning too.

| Questions | By words | With `bge-m3` | With `e5-small` |
|---|---|---|---|
| Asked in other words (34) | 53 % | 79 % | 65 % |
| An exact name (22) | 100 % | 100 % | 100 % |
| A number (13) | 100 % | 100 % | 100 % |

The choice of the model matters. `e5-small` finds more, but puts the right passage in first place less often than words alone on questions asked in other words (26 % against 32 %); `bge-m3` does so more often (50 %).

On 1,000 short documents (2,984 passages), with 2 CPUs for neo and the model together:

| | `bge-m3` | `e5-small` |
|---|---|---|
| Making the index | 6 min 20 | 1 min 30 |
| Room in the database | 4 MiB | 1.4 MiB |
| Memory of neo | 49 MiB, 6 more | 47 MiB, 3 more |
| Memory of the model, in its own program | 1.3 GiB | 0.7 GiB |
| A search (by words alone: 50 ms) | 180 ms | 130 ms |

A server with 1 GiB of memory holds neo and its index, but not `bge-m3` beside them: run the model on another machine. Models were run in their 8-bit versions; yours may be slower, and give slightly different results. [How to measure on your documents](https://github.com/NikkoAKstd/neo/blob/main/scripts/semantic/README.md).

## Scanned PDFs

A scanned page is an image: neo reads it with character recognition (OCR), **on the tools' machine, without sending anything elsewhere**. The Docker image has what it takes. Elsewhere, install two programs; no restart is needed:

| System | Command |
|---|---|
| Debian, Ubuntu | `sudo apt install tesseract-ocr poppler-utils` |
| Fedora | `sudo dnf install tesseract poppler-utils` |
| macOS | `brew install tesseract tesseract-lang poppler` |

- **Languages**: English comes with Tesseract. All the installed languages are used, four at most, French and English first. To add one: `tesseract-ocr-fra`, `tesseract-ocr-deu`, `tesseract-ocr-spa`… (Fedora: `tesseract-langpack-fra`…).
- **Time**: a few seconds per page, one page at a time. A long document is read in the background; the agent says which pages are missing, ask again a moment later.
- **Limits**: the first 200 scanned pages of a document. Handwriting is not read, and a poor scan gives errors: check names and figures on the page.
- **Checking**: Settings › System › *Doctor* says whether scanned pages are read, and what is missing.
- **Isolation**: both programs run in the tools daemon, without the daemon's variables, with bounded time and memory, and without a network when the system allows it to be removed.

## If the agent does not find anything

- **Scanned PDF**: if the agent answers "scanned images, without text", the programs above are missing, or the page has nothing legible.
- **Large folder, first question**: reading goes on in the background. The agent says how many documents remain to be read; ask again a moment later. The texts read then stay in memory as long as the files do not change.
- **Protected or damaged PDF**: it is named in the tool's result, with the reason.
- **The citation matters**: the link comes from the search, not from the model, but the sentence comes from the model. Open the page before relying on it for a decision.
