# Aurora

IDE nativa para Linux em Rust, com egui e WGPU. Programa novo, com as ideias da Sirius (C#, Windows).

## Comandos

```bash
cargo test                          # lógica e janela (a janela é desenhada só na memória)
AURORA_SHOTS=pasta cargo test ui::  # guarda cada cena dos testes como PNG
./install.sh                        # compila e instala em ~/.local
./empacotar.sh                      # pacote das Releases
```

Para abrir uma Aurora de teste sem tocar na de verdade, use `AURORA_SETTINGS` (arquivo de ajustes) e `AURORA_RUNTIME` (pasta do canal).

## Onde fica cada coisa

- `src/core`: lógica sem interface. `src/editor`: texto e tela do editor. `src/link`: conversas com outros programas. `src/ui`: a janela.
- `ui/app.rs` tem o estado e o quadro; cada painel é um `impl App` no próprio arquivo.
- O que demora roda em `Mail::work(tarefa, resposta)`. A interface nunca espera.

## Convenções

- Posições no texto são **bytes**; as do LSP são UTF-16 e só existem em `link/lsp_models.rs`. O texto na memória usa `\n`; a quebra e a codificação do arquivo voltam ao salvar.
- Linhas começam do zero no código. `Document::breakpoints` e `App::go_to` contam a partir de 1.
- Interface em português do Brasil, sem emoji e sem laranja. Toda ação existe também em botão, menu ou barra de comando.
- AltGr nunca é atalho (teclado ABNT2).
- Salvar nunca perde dados: arquivo temporário, conflito com o disco pergunta antes, excluir vai para a Lixeira.
- Nada é instalado, baixado ou enviado sem um clique.
- Comentários só para o que o código não diz.

## Nova versão

Aumente `version` no `Cargo.toml`, rode `./empacotar.sh` e publique `dist/aurora-linux-x86_64.tar.gz` numa Release com a etiqueta `vX.Y.Z`. O nome do arquivo é fixo: é por ele que a atualização de dentro da Aurora o encontra.
