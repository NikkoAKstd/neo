# Mesurer la recherche par le sens

`questions.json` : 69 questions en français et en anglais sur la documentation de neo (`docs/`), avec le texte que le bon passage contient. Trois sortes : `meaning` (d'autres mots que ceux du document), `exact` (un nom écrit dans le document), `number`.

Il faut un modèle derrière une adresse `/v1/embeddings`, par exemple celle d'Ollama :

```sh
cargo build --release -p neo-server --example semantic_measure
M=target/release/examples/semantic_measure

# Avant et après, pour chaque sorte de question.
$M quality scripts/semantic/questions.json docs http://127.0.0.1:11434/v1 bge-m3
# Pour un modèle qui veut des préfixes :
$M quality scripts/semantic/questions.json docs http://127.0.0.1:11434/v1 e5 "query: " "passage: "

# Temps, disque et mémoire sur 1 000 documents.
$M load 1000 http://127.0.0.1:11434/v1 bge-m3
```

Les documents sont lus par le code du démon d'outils et les vecteurs passent par une vraie base SQLite ; seul le socket entre les deux processus manque. Les résultats publiés sont dans [`docs/documents.md`](../../docs/documents.md#what-to-expect).

Si une question ne trouve plus rien par les mots alors que la documentation a changé, corrigez son texte attendu, pas le classement.
