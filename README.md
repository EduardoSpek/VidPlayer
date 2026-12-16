# VidPlayer

Player de vídeos **leve** para Windows, feito em **Rust**, com decodificação via **FFmpeg**, saída de áudio **WASAPI** e interface **egui/eframe**.

Reproduz praticamente qualquer container/codec que o FFmpeg instalado suporte — MP4, MKV, WebM, AVI, MOV, MPEG-TS, FLV, WMV, GIF e arquivos apenas de áudio.

**Desenvolvido por Eduardo Spek** · [@eduardospek](https://www.instagram.com/eduardospek)

---

## Recursos

- **Qualquer formato** que o FFmpeg suportar (H.264, HEVC, AV1, VP9, MPEG-2/4, AAC, Opus, FLAC, MP3, PCM…).
- **Sincronização A/V real**: o áudio WASAPI é o relógio mestre; o vídeo é exibido pelo PTS, sem drift acumulado.
- **Aceleração por hardware automática** (`d3d11va`/`dxva2` quando disponível) com retry transparente em software.
- **Filas limitadas e backpressure**: o FFmpeg para de decodificar quando a UI está ocupada; memória previsível.
- **Descarte inteligente de quadros atrasados**, mantendo o vídeo no tempo do áudio após engasgos.
- **Tela cheia**, arrastar e soltar, barra de progresso arrastável, volume, mudo e atalhos de teclado.
- **Controles que só aparecem quando o mouse se mexe**: começam ocultos ao abrir o vídeo; em janela somem na hora em que o ponteiro sai do player e em tela cheia somem após alguns segundos sem movimento.
- **Instância única**: abrir outro arquivo reaproveita a janela já aberta, em vez de criar uma segunda.
- **Playlist lateral** (botão "Playlist" ou `Ctrl+P`): adicione uma pasta inteira ou arquivos individuais, remova itens com o ✕, clique para reproduzir e navegue com Anterior/Próximo. Ao adicionar uma pasta, escolha entre **substituir** a lista ou **mesclar** sem duplicar — inclusive ao arrastar uma pasta para a janela.
- **Playlist automática (opcional, em Ajustes)**: ao abrir um arquivo, a playlist pode ser montada com todos os arquivos da pasta dele, exibindo o painel em seguida; e há opção de avançar automaticamente para o próximo item ao terminar o vídeo.
- **Posicionamento rápido**: `Ctrl+0` volta ao tamanho padrão e centraliza a janela; `Ctrl+1`/`Ctrl+2` encaixam a janela como faixa lateral (30% da largura, altura da área útil) à esquerda/direita.
- **Sempre visível (Always on Top)** opcional em Ajustes.
- **Lembrar tamanho e posição** (opcional em Ajustes): a janela reabre exatamente onde e do tamanho em que foi deixada, inclusive no modo de faixa lateral das hotkeys.
- **Resolução de decodificação configurável** (4K, 1440p, 1080p, 720p, 480p ou nativa).
- **FPS opcional no canto superior esquerdo** (Ajustes): visor de sete segmentos verde com a taxa real informada pelo FFprobe durante a reprodução.
- **Informações do arquivo** (ícone de informação na barra de controles): duração, tamanho, resolução, FPS, codecs, container, taxa de bits e caminho completo.
- **Reprodução em loop** (seta circular na barra de controles): ao chegar ao fim, o vídeo recomeça do início sem passar pelo estado de encerrado.
- **Estatísticas em tempo real** (tecla `I`): quadros, descartados, fila, buffer, underruns e drift.
- Tema escuro, janela centralizada na tela e ajustada ao monitor, sem janela de console, e preferências persistentes.
- **Modo de diagnóstico headless** (`--diagnose`) para validar arquivos e medir A/V.

## Requisitos

- Windows 10 ou 11 (x64).
- [`FFmpeg`](https://ffmpeg.org/) disponível no `PATH` **ou** `ffmpeg.exe`/`ffprobe.exe` ao lado do `VidPlayer.exe`.
  - O VidPlayer não redistribui o FFmpeg. Formatos suportados = formatos do FFmpeg instalado.
- Para compilar: Rust estável (edition 2021).

## Compilando

```powershell
cargo build --release
# ou
.\build.ps1
```

O script gera `dist\VidPlayer.exe` e copia o ícone para `dist\VidPlayer.ico`.

O ícone do app vem de `icon\icon_vidplayer.png`, convertido por `icon\build-icon.ps1` em `icon_vidplayer_256.rgba` (janela/taskbar e logo da tela inicial) e `icon_vidplayer.ico` (executável/atalho). Se trocar o PNG, execute o script novamente:

```powershell
.\icon\build-icon.ps1
```

## Como usar

```powershell
vidplayer.exe "C:\Videos\meu-video.mkv"
```

Ou abra o app e use **Abrir** / arraste um arquivo para a janela. **Ajustes** e **Sobre** também ficam disponíveis na tela inicial, no canto superior direito.

O VidPlayer mantém uma única janela: se você abrir outro arquivo (inclusive pelo atalho ou por `vidplayer.exe "video.mkv"`) enquanto ele já estiver rodando, o vídeo é aberto na janela existente, que vem para frente. Executar sem arquivo apenas traz a janela para frente.

### Atalhos

| Tecla | Ação |
| --- | --- |
| `Espaço` | Reproduzir / pausar |
| `←` / `→` | Voltar / avançar 5 s |
| `Shift+←` / `Shift+→` | Voltar / avançar 30 s |
| `↑` / `↓` | Volume |
| `M` | Mudo |
| `F` ou `Enter` | Tela cheia |
| `Esc` | Sair da tela cheia / fechar diálogos |
| `Home` / `End` | Início / fim |
| `I` | Estatísticas de A/V |
| `Ctrl+O` | Abrir arquivo |
| `Ctrl+P` | Exibir / ocultar o painel da playlist |
| `Ctrl+0` / `Ctrl+Num0` | Volta ao tamanho padrão e centraliza a janela, sem interromper o vídeo |
| `Ctrl+1` / `Ctrl+Num1` | Faixa lateral esquerda (30% da largura, altura da área útil) |
| `Ctrl+2` / `Ctrl+Num2` | Faixa lateral direita (30% da largura, altura da área útil) |

Os atalhos de posicionamento também funcionam com o teclado numérico (`Num0`, `Num1`, `Num2`). Em tela cheia, eles saem da tela cheia antes de aplicar o layout.

Clique no vídeo para reproduzir/pausar; duplo clique alterna a tela cheia. Os controles só aparecem com o mouse em cima do player: começam ocultos ao abrir o vídeo e somem assim que o ponteiro sai. Em tela cheia, como o ponteiro está sempre sobre o player, eles se escondem após alguns segundos sem movimento. Na barra de controles, o ícone de informação abre a janela com todos os dados do arquivo e a seta circular liga/desliga a reprodução em loop. Ao abrir um vídeo, a janela vem para frente mesmo que estivesse atrás de outras ou minimizada.

## Diagnóstico

```powershell
vidplayer.exe --diagnose "C:\Videos\meu-video.mkv" 5
```

O modo headless abre o arquivo, reproduz por N segundos e imprime metadados, quadros decodificados, descartados, buffer, underruns e drift. Retorna código de erro se nada for decodificado. Para salvar a saída em arquivo: `vidplayer.exe --diagnose "C:\Videos\meu-video.mkv" 5 > diagnostico.txt`.

## Arquitetura

| Módulo | Responsabilidade |
| --- | --- |
| `engine::probe` | Metadados via `ffprobe` (duração, dimensões, rotação, fps, áudio). |
| `engine::video` | Processo FFmpeg → RGBA, fila limitada, PTS determinístico, retry sem hardware. |
| `engine::audio` | FFmpeg → PCM f32, ring buffer, saída WASAPI e relógio mestre. |
| `engine::clock` | Tempo de mídia baseado no áudio (ou monotônico sem áudio). |
| `engine::sync` | Política de seleção/descarte de quadros por PTS. |
| `engine::session` | Orquestra abertura, play/pause, seek, buffering e fim. |
| `playlist` | Varredura de pastas, ordenação natural, dedup e navegação da playlist. |
| `app` / `theme` | Interface egui, atalhos, tela cheia, ajustes e créditos. |

### Sincronização A/V

1. O FFmpeg decodifica o áudio na taxa/canais do dispositivo e o vídeo em RGBA na resolução escolhida.
2. O áudio entra num ring buffer de 2 s; a reprodução só começa com 300 ms pré-bufferizados.
3. O tempo de mídia é `base + quadros_consumidos / taxa` — o dispositivo WASAPI dita o ritmo.
4. O vídeo exibe o quadro mais recente cujo PTS já chegou; quadros atrasados mais de 120 ms são descartados.
5. Um seek reinicia os dois decodificadores na mesma posição e reancora o relógio.

## Testes

```powershell
cargo test                 # unitários + integração (gera mídia real com FFmpeg)
cargo test -- --ignored    # teste de saída WASAPI (requer dispositivo de áudio)
```

Os testes de integração geram MP4/H.264, MKV, WebM/VP9, AVI/MPEG-4 e MOV/PCM em diretório temporário, validam metadados, decodificação, PTS monotônico, seek e o recomeço automático da reprodução em loop.

## Preferências

`%APPDATA%\VidPlayer\settings.json` (UTF-8 sem BOM): volume, mudo, resolução máxima, aceleração por hardware, ocultação automática dos controles, sempre visível, lembrar tamanho/posição, último diretório, tamanho/posição da janela e a playlist (arquivos, painel visível, montar da pasta ao abrir, exibir ao montar, avançar ao terminar e substituir/mesclar ao adicionar pasta).

## Limitações conhecidas

- Legendas ainda não são renderizadas.
- A playlist guarda apenas os arquivos diretos das pastas adicionadas (sem recursão) e não tem modo aleatório/repetir lista.
- A decodificação depende do FFmpeg externo; a aceleração por hardware varia conforme driver/codec e cai para software automaticamente.
- A janela é ajustada ao monitor na primeira execução e abre centralizada; com “Lembrar tamanho e posição” ativo em Ajustes, reabre no lugar e tamanho salvos (se o layout dos monitores mudar, a posição salva pode ficar fora da tela).
- Os atalhos `Ctrl+1`/`Ctrl+2` usam o monitor principal como referência; em configurações com vários monitores, a faixa lateral pode aparecer no monitor principal.

## Licença

MIT. Consulte [LICENSE](LICENSE).
