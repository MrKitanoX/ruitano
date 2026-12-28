# RUITANO

Filtro de ruído de microfone para o Windows 11, para usar em qualquer aplicativo de chamada: Discord, WhatsApp, Meet e outros. A voz é tratada no seu computador, com pouco uso de processador e sem usar a placa de vídeo.

![Abas Voz, Efeitos e Transmitir](assets/telas/abas.png)

## O que faz
- **Filtro de ruído** com intensidade de 0 a 100, cancelamento de eco e volume da voz.
- **Volume automático**: sua voz sai sempre na mesma altura, e o programa avisa quando ela estoura no microfone.
- **Apertar para falar**: o microfone só abre enquanto você segura uma tecla ou um botão lateral do mouse.
- **Perfis**: guarde seus ajustes para jogo, reunião ou o que quiser e troque tudo de uma vez, pela janela, pela bandeja ou por uma tecla. Um perfil também pode ligar sozinho com um jogo.
- **Timbre da voz**: 5 opções prontas (Natural, Clara, Encorpada, Locutor e Suave) e ajuste de grave, clareza e brilho. Você grava 6 segundos e troca de timbre ouvindo a mesma gravação.
- **Ouvir ao vivo**: escute no fone a sua voz do jeito que a chamada ouve.
- **Ajustar para mim**: fale por 10 segundos e o programa acerta o filtro e o volume para o seu microfone.
- **Efeitos de voz**: 21 vozes (feminina, masculina, afinado, coro, robô, videogame e outras), com força ajustável e uma tecla para cada um. A tecla pode ligar e desligar ou valer só enquanto você segura.
- **Suas vozes**: monte até 12, com tom, garganta, tremor, rouquidão e eco. Cada uma tem nome, tecla e um código curto para mandar a um amigo.
- **Transmitir**: o som de um aplicativo e os seus próprios sons (MP3, WAV, M4A, OGG, FLAC, WMA e vídeos), com nome, foto, trecho e tecla. Tem busca, favoritos, categorias, sorteio, som de fundo, gravação pelo microfone e dez sons prontos.
- **Avisos claros**: mostra qual aplicativo está ouvindo você, avisa quando algum usa o microfone sem o filtro e deixa o ícone vermelho quando você está mudo.
- **Atalhos** que valem dentro de jogos e funcionam com o Stream Deck.
- **Aparência**: seis cores, tema claro ou escuro, tamanho das letras e uma janela pequena que fica na frente das outras.
- **Cópia de segurança** dos seus ajustes, sons, vozes e perfis em um arquivo.
- **Atualização** por um botão, dentro do próprio programa. Cada versão é assinada, e o programa recusa a que não for.

## Instalar
1. Baixe o `Ruitano-Setup.exe` na [página de versões](https://github.com/MrKitanoX/ruitano/releases/latest). O `Ruitano.exe` é a versão que abre sem instalar.
2. O programa ainda não tem o certificado pago que o Windows reconhece, então o Windows pode mostrar um aviso ao abrir. Baixe só desta página.
3. Instale o [VB-CABLE](https://vb-audio.com/Cable/), o microfone virtual que leva a voz para a chamada. O RUITANO avisa quando ele falta.
4. No aplicativo de chamada, escolha o microfone que o RUITANO mostra na aba Voz.

## Comandos
| Comando | O que faz |
|---|---|
| `Ruitano.exe --tocar 3` | Toca o som de número ou nome indicado |
| `Ruitano.exe --parar` | Para todos os sons |
| `Ruitano.exe --sortear memes` | Toca um som qualquer da categoria. Sem nome, de toda a lista |
| `Ruitano.exe --mudo` | Silencia ou devolve a sua voz. Com `ligar` ou `desligar`, só faz isso |
| `Ruitano.exe --voz 2` | Liga ou desliga a voz sua de número ou nome indicado |
| `Ruitano.exe --efeito robo` | Liga um efeito. Sem nome, liga ou desliga o último |
| `Ruitano.exe --filtro` | Liga ou desliga o filtro |
| `Ruitano.exe --perfil jogo` | Usa o perfil de número ou nome indicado |

## Compilar
Precisa do [Rust](https://rustup.rs) e do "Desenvolvimento para desktop com C++" do Visual Studio.

```powershell
cargo build --release
cd installer; cargo build --release
```

A pasta `driver` tem um microfone virtual próprio, ainda experimental: nunca foi carregado no Windows e não vai no instalador.

## Privacidade
A voz não sai do seu computador e não há coleta de dados. Os detalhes estão em [PRIVACIDADE.md](PRIVACIDADE.md).

## Licença
[MIT](LICENSE). Você pode usar, mudar e distribuir, desde que mantenha o aviso de autoria. Os componentes de terceiros têm licenças próprias.

## Créditos
Criado por **MrKitanoX**. Programado com o Claude, da Anthropic.

O filtro usa o [DeepFilterNet 3](https://github.com/Rikorose/DeepFilterNet), de Hendrik Schröter. O cancelamento de eco usa o porte do WebRTC AEC3 do projeto Sonora. O VB-CABLE é da VB-Audio e é instalado à parte. A lista completa, com as licenças, está em [assets/licencas.txt](assets/licencas.txt).
