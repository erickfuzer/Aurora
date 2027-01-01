<div align="center">

<img src="assets/icons/aurora-128.png" alt="" width="96">

# Aurora

IDE **nativa** para Linux, simples e direta, sem WebView nem Electron. Editor, terminal, Git e inteligência de código no mesmo lugar, numa interface que sai da frente do seu código.

![Rust](https://img.shields.io/badge/Rust-000000?style=for-the-badge&logo=rust&logoColor=white)
![WGPU](https://img.shields.io/badge/WGPU-3F5F8F?style=for-the-badge)
![Linux](https://img.shields.io/badge/Linux-16171A?style=for-the-badge&logo=linux&logoColor=white)

<img src="docs/editor.png" alt="Aurora no tema grafite com um arquivo PHP aberto, a árvore de arquivos com marcas do Git e a cápsula de comandos na parte de baixo" width="760">
<br><br>

[![Site](https://img.shields.io/badge/Site-16171A?style=for-the-badge)](https://erickfuzer.github.io/Aurora/)
[![Baixar](https://img.shields.io/badge/▶_Baixar-3F5F8F?style=for-the-badge)](https://github.com/erickfuzer/Aurora/releases/latest)

</div>

> [!NOTE]
> A Aurora nasceu da Sirius, minha IDE em C# para Windows, mas é um programa novo: foi escrita do zero em Rust, para Linux, com a interface desenhada pela placa de vídeo.

## Funcionalidades

- **Editor:** abas, dois arquivos lado a lado, sintaxe colorida, zoom, temas claro e grafite, modo foco e quebra de linha. Aspas, parênteses, chaves e tags de HTML se fecham enquanto você digita
- **Barra de comando:** <kbd>Ctrl</kbd> <kbd>K</kbd> encontra arquivos e executa ações. `@` lista funções e seletores, e `:` vai para uma linha
- **Procurar e substituir:** no arquivo ou no projeto inteiro, com maiúsculas, palavra inteira e expressão regular
- **Emmet e atalhos:** em HTML e PHP, `div.cartao>h2+p` vira o HTML pronto. Em CSS, `m10` vira `margin: 10px;`. PHP, JavaScript, TypeScript, C#, C, C++ e Markdown têm os atalhos de fábrica do VS Code. O <kbd>Tab</kbd> pula de campo em campo
- **Cores do CSS:** um quadradinho mostra cada cor no código, e clicar nele abre um seletor
- **Inteligência de código:** autocompletar, erros, ir para a definição, encontrar usos, dicas e renomear símbolo. Se faltar o suporte a uma linguagem, a Aurora oferece a instalação
- **Terminal integrado:** a cápsula flutuante se abre em um terminal completo. O botão Executar detecta o comando do projeto, e os erros da saída são clicáveis
- **Depuração de PHP:** clique na margem para marcar uma linha, execute e abra a página. A Aurora para ali e mostra as variáveis, a pilha de chamadas e o que a página já escreveu. Um ponto pode ter condição, e dá para vigiar expressões
- **Git:** mudanças na árvore e na margem, comparação lado a lado, conflitos resolvidos com um clique, commit por arquivo, descartar, enviar, receber, branches e histórico
- **Navegador que recarrega sozinho:** a página aberta pela Aurora se atualiza quando você salva. Mudou só o CSS? O estilo troca sem recarregar
- **Imagens:** PNG, JPG, GIF, WebP, BMP e ICO numa aba, com zoom e animação. O SVG abre como código, com o desenho ao lado
- **Cuidado com o seu trabalho:** salvar mantém a codificação do arquivo e passa por um arquivo temporário, criar nunca sobrescreve e excluir vai para a Lixeira
- **Pronta para ABNT2:** o <kbd>AltGr</kbd> nunca aciona um atalho

<details>
<summary>Ver o Git, a depuração e as outras telas</summary>
<br>
<img src="docs/comparacao.png" alt="Painel de Git com a lista de mudanças e a comparação lado a lado de um arquivo PHP" width="760">
<br><br>
<img src="docs/depuracao.png" alt="Depuração parada numa linha, com as variáveis, as chamadas e o que a página escreveu" width="760">
<br><br>
<img src="docs/comando.png" alt="Barra de comando aberta sobre o editor, listando arquivos e ações com seus atalhos" width="760">
<br><br>
<img src="docs/terminal.png" alt="Cápsula aberta com a saída de um comando" width="760">
<br><br>
<img src="docs/cores.png" alt="Arquivo CSS com o seletor de cor aberto" width="760">
<br><br>
<img src="docs/claro.png" alt="Aurora no tema claro com a comparação de um arquivo" width="760">
</details>

### Com o Claude Code no terminal

O [Claude Code](https://claude.com/claude-code) roda no terminal da Aurora. Em Configurações, Claude Code, dá para deixar que ele veja o que você vê: o arquivo e o trecho selecionado, os erros, a depuração parada e a saída do Executar. Ele só lê, por [MCP](https://modelcontextprotocol.io), e nada sai do computador por conta da Aurora.

## Como instalar

Precisa de um Linux de 64 bits, com Wayland ou X11, e de uma placa de vídeo com Vulkan ou OpenGL. O pacote pronto pede a glibc 2.44 ou mais nova, como no Arch e no CachyOS atualizados. Em outros, compile pelo código.

**Pacote pronto:** baixe o `aurora-linux-x86_64.tar.gz` em [Releases](https://github.com/erickfuzer/Aurora/releases/latest), extraia e rode:

```bash
./install.sh
```

**Pelo código**, com o [Rust](https://rustup.rs):

```bash
git clone https://github.com/erickfuzer/Aurora.git
cd Aurora
./install.sh
```

A instalação é só para o seu usuário, em `~/.local`, sem sudo. Com `--padrao`, código e texto passam a abrir com ela. Com `--remove`, ela sai e as configurações ficam.

### Atalhos

| Atalho | Ação |
|---|---|
| <kbd>Ctrl</kbd> <kbd>K</kbd> | Barra de comando |
| <kbd>Ctrl</kbd> <kbd>O</kbd> e <kbd>Ctrl</kbd> <kbd>N</kbd> | Abrir pasta e nova aba |
| <kbd>Ctrl</kbd> <kbd>S</kbd> e <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>S</kbd> | Salvar e salvar como |
| <kbd>Ctrl</kbd> <kbd>W</kbd> | Fechar aba |
| <kbd>Ctrl</kbd> <kbd>\</kbd> | Dividir o editor |
| <kbd>Ctrl</kbd> <kbd>F</kbd> e <kbd>Ctrl</kbd> <kbd>H</kbd> | Procurar e substituir no arquivo |
| <kbd>F3</kbd> e <kbd>Shift</kbd> <kbd>F3</kbd> | Próximo e anterior resultado |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>F</kbd> | Buscar no projeto |
| <kbd>Ctrl</kbd> <kbd>G</kbd> | Ir para a linha |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>O</kbd> | Ir para função, classe ou seletor |
| <kbd>Ctrl</kbd> <kbd>Espaço</kbd> | Mostrar sugestões |
| <kbd>F12</kbd> e <kbd>Shift</kbd> <kbd>F12</kbd> | Ir para a definição e encontrar usos |
| <kbd>F2</kbd> | Renomear símbolo, ou o arquivo na lista |
| <kbd>Ctrl</kbd> <kbd>;</kbd> | Comentar linhas |
| <kbd>Alt</kbd> <kbd>↑</kbd> e <kbd>Alt</kbd> <kbd>↓</kbd> | Mover linhas |
| <kbd>Shift</kbd> <kbd>Alt</kbd> <kbd>F</kbd> | Formatar o arquivo |
| <kbd>F5</kbd> | Executar ou parar. Parado numa linha marcada, continuar |
| <kbd>Ctrl</kbd> <kbd>J</kbd> | Terminal |
| <kbd>Ctrl</kbd> <kbd>Shift</kbd> <kbd>G</kbd> | Git |
| <kbd>Ctrl</kbd> <kbd>.</kbd> | Modo foco |
| <kbd>Ctrl</kbd> <kbd>,</kbd> | Configurações |

## Como funciona

A janela é desenhada pelo [egui](https://github.com/emilk/egui) sobre o [WGPU](https://wgpu.rs). O editor e a tela do terminal são próprios, com a sintaxe do [syntect](https://github.com/trishume/syntect) e as sequências de terminal interpretadas pelo [alacritty_terminal](https://github.com/alacritty/alacritty).

A inteligência de código conversa com servidores de linguagem pelo protocolo LSP. O Git é o seu próprio `git`. A depuração usa o [Xdebug](https://xdebug.org), ligado só durante a execução, sem mudar o PHP do sistema.

A única consulta que a Aurora faz por conta própria é perguntar à API pública do GitHub qual é a última versão, uma vez por abertura. Ela pode ser desligada nas Configurações, e nada é baixado sem o seu clique.

## Limitações conhecidas

- A depuração é só de PHP. A conversa com o Xdebug tem testes com um Xdebug simulado, mas ainda não foi usada com um de verdade no Linux.
- Stash, juntar branches, rebase e tags ficam para o terminal.
- Formatar e encontrar usos dependem do servidor da linguagem.
- AVIF, TIFF e HEIC não abrem como imagem.

## Estrutura

```
Aurora/
├── src/core/      # lógica sem interface: arquivos, busca, Git, Emmet, cores e configurações
├── src/editor/    # texto, desfazer, sintaxe e a tela do editor
├── src/link/      # servidores de linguagem, Xdebug, navegador, MCP e janela única
├── src/ui/        # a janela e os painéis
├── assets/        # ícones, fontes, Emmet e atalhos
├── install.sh     # instala e desinstala
└── empacotar.sh   # gera o pacote das Releases
```

## Créditos

As abreviações do [Emmet](https://emmet.io), os atalhos de fábrica do [VS Code](https://github.com/microsoft/vscode) e os ícones do [Material Icon Theme](https://github.com/material-extensions/vscode-material-icon-theme) são da licença MIT. As fontes [Geist](https://vercel.com/font) e [IBM Plex Mono](https://www.ibm.com/plex/) são da SIL Open Font. Os textos das licenças ficam ao lado de cada um, em `assets`. Desenvolvido com o auxílio do [Claude](https://claude.ai) (Anthropic).

## Licença

[MIT](LICENSE): use, modifique e distribua à vontade.
