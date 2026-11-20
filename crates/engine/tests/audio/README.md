Test recordings for `tests/real_model.rs`: synthetic speech, 16 kHz, mono, 16-bit.

Made with eSpeak NG 1.52.0 and ffmpeg (no person's voice, nothing to license):

```sh
espeak-ng -v fa -s 140 -w fa.wav "سلام. امروز هوا خوب است. من کتاب دارم."
espeak-ng -v en-us -s 150 -w en.wav "Good morning. I would like a cup of tea today."
ffmpeg -i fa.wav -ar 16000 -ac 1 -c:a pcm_s16le -bitexact espeak-fa.wav
ffmpeg -i en.wav -ar 16000 -ac 1 -c:a pcm_s16le -bitexact espeak-en.wav
```

The speech models were trained on people, so they hear this robot voice badly. The
test only asks for the words they do get.
