# m815-rs

Reimplementacao em Rust do software oficial do Redragon M815 ("Mouse Drive Beta"), feita por engenharia
reversa. Veja `PROTOCOL.md` para o protocolo.

## Status honesto
Validado no mouse real, via dongle 2.4G (3554:F5D5): abrir o canal, leitura da flash, **bateria** (55%, 3924 mV), firmware, e a **gravacao de DPI e da
quantidade de estagios**. Ainda nao testados no hardware: macros, atalhos, iluminacao e funcao dos botoes (so no mouse simulado).
- **Bluetooth**: so a bateria (o firmware nao expoe canal de configuracao: confirmado em Windows, iOS e Android).
- **Taxa de polling**: o mouse aceita gravar 2000/4000 Hz mas volta para 1000 Hz (o app agora confere de novo apos ~2,5 s e avisa). Use o Teste de polling.
- No modo 2.4G o mouse dorme quando parado: se o app disser "o mouse nao responde", mova-o (o app oficial tem a mesma mensagem).

## Interface grafica
`mousehub.exe` (ou `MouseHub.exe`), o painel dos mouses M815 e Attack Shark X11: Inicio (mouses conectados), DPI, Botoes, Macros, Iluminacao, Desempenho, **Teste de polling**, **Bateria** e Backup. A comunicacao roda em
outra thread (a janela nao trava); alteracoes ficam pendentes ate "Aplicar" (Ctrl+S); so conta como alteracao o que muda de verdade (diff semantico, com a lista
na dica do aviso); a gravacao faz backup, confere lendo de volta e confere de novo depois de alguns segundos.
`mousehub.exe --demo` usa um mouse simulado; `--flash ARQUIVO` simula com uma flash salva.

## Bateria e registros
`%APPDATA%\m815attery-log.csv` (a cada mudanca de nivel e a cada 5 min) e `usage-log.csv` (conexoes, online/offline, gravacoes, testes). A pagina Bateria calcula o
consumo por hora, a duracao total estimada e o tempo em cada nivel. `m815 log` registra sem abrir a janela. Os testes usam `M815_DATA_DIR` (pasta temporaria).

## Uso
```
m815 devices                         # acha o mouse (cabo VID 3554:F55E, dongle 3554:F5D5)
m815 backup original.bin             # salva toda a flash
m815 info                            # firmware, bateria, perfil, polling, DPI, LEDs, botoes
m815 dpi set 2 1600                  # estagio 2 = 1600 DPI (50..10000/50; 10100..12000/100)
m815 dpi count 4 | select 2 | color 2 0 255 0
m815 rate 1000                       # 125/250/500/1000/2000/4000 Hz
m815 set debounce 8 | motion-sync 1 | angle-snapping 0 | ripple 0 | ...
m815 led dpi --brightness 128 --enable 1
m815 led bar --mode 1 --rgb 255 0 0 --speed 5 --brightness 9
m815 key list | key set 3 mouse:left | key set 5 dpi:loop | key set 6 macro:0:1
m815 macro set 0 minhamacro macro.txt   # roteiro abaixo
m815 shortcut set 0 "down ctrl, down c, up c, up ctrl"
m815 profile [N]    m815 restore original.bin    m815 reset --yes
m815 pollrate        # teste de taxa de polling (mova o mouse em circulos)
m815 log             # registra bateria/eventos em %APPDATA%\m815 (Ctrl+C encerra)
m815 raw 04 --len 0  # depuracao: comando cru;  m815 sniff = escuta pacotes
m815 ble-battery [--name mouse | --address D3:E5:45:64:22:7F]   # unica funcao por Bluetooth
```

Roteiro de macro (uma instrucao por linha, `#` comenta; 2 a 70 acoes no total):
```
down ctrl      # tecla pressionada
tap c          # pressionada e solta
up ctrl
delay 50       # ms, somado a acao anterior
click left     # botao do mouse (left right middle back forward)
```

Todo comando que grava salva antes um `m815-backup-<epoch>.bin`, grava so os trechos que mudaram e confere lendo de volta.

## Desenvolvimento
`cargo test` (55 testes: protocolo, flash, macros, DPI, diff, bateria, polling e a interface sem janela, inclusive com a flash real em `tests/fixtures`). `src/bin/ble_probe.rs` lista os servicos GATT de um mouse BLE.
