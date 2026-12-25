# Asking your documents

Drop PDFs or notes into a project and ask your question: the agent searches the documents, answers, and cites the page. A click on the citation opens the PDF at that page.

![An answer drawn from the project's documents, each source linking to its page](assets/screenshots/web/chat-citations.png)

Nothing leaves for the search: no index to build, no service to connect. Only the passages found are given to the model you chose, as with any file the agent reads.

## Adding documents

1. Open **Projects** and choose your project. For a project that only lives in neo, create it with "A folder managed by Neo".
2. Drag your files into the **Documents** area, or click *Add documents*.
3. Start a conversation in that project and ask your question.

![Documents dropped into a project](assets/screenshots/web/project-documents.png)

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

The search is on **words**: accents, capitals, plurals and common endings in French and English are ignored. It does not know synonyms; the agent rephrases when a first try finds nothing.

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
