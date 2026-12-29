# Solera

Un hub para instalar y actualizar con prudencia las apps que usas de GitHub, en Windows. Pegas el enlace de un proyecto y Solera se encarga del resto, pero deja reposar cada versión antes de ponerla: si sale rota o comprometida, hay unos días para que alguien lo note.

- **Al salir una versión:** aparece en la lista, sin avisar.
- **A los 3 días:** avisa.
- **A los 5 días:** instala la más nueva que ya los tenga, aunque haya otra más reciente.

Los plazos se cambian en Ajustes, y cada app puede ir sin espera o instalar solo cuando se pide.

## Añadir una app

Pulsa «Añadir de GitHub» y pega el enlace, por ejemplo `https://github.com/seerge/g-helper`. Sirve cualquier proyecto público que tenga en sus releases un `.exe` o un `.msi` de 64 bits. Los que solo publican un `.zip` todavía no se admiten.

Solo cuentan las versiones estables. Las que el autor marca como «Pre-release» o etiqueta como `-beta`, `-rc` o `-nightly` se descartan.

Usa el proyecto original y no un fork, y añade solo autores en los que confíes.

Solera puede desactivar la actualización automática de rustyfiles, Aeri y Zed. En las apps que añadas tú, eso se cambia dentro de la propia app. Stream Tube solo pregunta al abrirse: se apaga en sus ajustes, en «Check for updates at startup».

## Apps incluidas

rustyfiles, Aeri (antes ytm-rs), Zed y Stream Tube. Rays Tuner va en «Personales», que no entra en «Instalar todo» ni en la lista que se comparte.

La lista se exporta y se importa desde Ajustes, para llevarla a otra PC o pasársela a alguien.

## Ajustes

- **Actualizaciones:** días para avisar y para instalar, o que Solera nunca instale sin preguntar.
- **General:** idioma, tamaño de la interfaz, qué avisos de Windows salen, inicio con Windows y bandeja del sistema.
- **Carpetas:** dónde se ponen las apps portables nuevas. Los instaladores usan su propia carpeta, y lo que ya tienes no se mueve.

Está en español, inglés, portugués y francés. Al abrirla por primera vez usa el idioma de Windows. Cada traducción es un archivo de `assets/lang`, con el texto en español como clave, y las pruebas avisan si falta alguno.

## Se actualiza a sí misma

Solera espera con sus propias versiones lo mismo que con las demás. Cambia su `.exe` en la misma carpeta, deja el anterior como `.anterior` y se reinicia cuando la ventana está cerrada. Se desactiva en Ajustes.

## Cómo protege

- Solo instala un archivo si su SHA-256 coincide con el que publica GitHub.
- Si el archivo de una versión cambia después de publicarse, o el repositorio pasa a otra cuenta, no lo instala.
- La espera cuenta desde la subida del archivo si es posterior a la publicación.
- Justo antes de instalar comprueba que la versión sigue publicada.
- Nunca cierra una app abierta: espera a que la cierres.
- Distingue la copia instalada de la portable. Si no reconoce una copia, no la toca.

El SHA-256 detecta archivos alterados, no a un autor comprometido. Contra eso está la espera.

## Compilar

En Ubuntu 24.04, con `mingw-w64`: `./compilar.sh`. Deja `target/salida/solera.exe`.

`cargo test` pasa las pruebas. La opción `--features pruebas` permite usar otro servidor y otra fecha; el `.exe` que se reparte no la lleva.

Proyecto de [Luuizzz](https://github.com/Luuizzz), hecho con ayuda de Claude. Licencia MIT.
