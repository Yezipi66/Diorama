/**
 * 台词朗读：一条台词切成几段，逐段合成、逐段播放；多条台词排队。
 *
 * # 第一声尽量早
 *
 * 播第 n 段的同时请求第 n+1 段。整条一起合成要等最慢那段，零样本引擎上一条
 * 长台词能拖十几秒；逐段走，第一段一回来就出声。
 *
 * # 只有一个播放器
 *
 * 同一时刻只读一条。点另一条的「朗读」会停掉当前这条、清空队列再读新的：
 * 用户点的是「我要听这一句」，不是「排在后面」。自动朗读才排队。
 *
 * # 停止是真的停
 *
 * 停止时把代数加一：还在路上的合成回来后发现代数变了，直接丢掉，不会在
 * 停止之后又冒出一段声音。
 */
import { useCallback, useEffect, useRef, useState } from "react";

import { ttsSegments, ttsSpeak, ttsStatus, type TtsStatusDto } from "../../api";
import type { Message } from "../../types/Message";

export interface TtsPlaying {
  messageId: string;
  speaker: string;
  /** 正在等第一段合成。 */
  loading: boolean;
}

export interface TtsPlayer {
  status: TtsStatusDto | null;
  playing: TtsPlaying | null;
  /** 立即读这一条（停掉正在读的）。 */
  play: (message: Message, speaker: string) => void;
  /** 排到队尾（自动朗读用）。 */
  enqueue: (message: Message, speaker: string) => void;
  stop: () => void;
  /** 设置页改过之后重读一次开关。 */
  refreshStatus: () => void;
}

interface Job {
  message: Message;
  speaker: string;
}

export function useTtsPlayer(
  onError: (message: string) => void,
  /** 读出来了但有话要说（换过的声音没读出来、改用了默认）。 */
  onNotice?: (message: string) => void,
): TtsPlayer {
  const [status, setStatus] = useState<TtsStatusDto | null>(null);
  const [playing, setPlaying] = useState<TtsPlaying | null>(null);
  const audioRef = useRef<HTMLAudioElement | null>(null);
  const queueRef = useRef<Job[]>([]);
  const runningRef = useRef(false);
  const generationRef = useRef(0);
  const onErrorRef = useRef(onError);
  onErrorRef.current = onError;
  const onNoticeRef = useRef(onNotice);
  onNoticeRef.current = onNotice;
  //  同一份没做的声音一次朗读里只提示一次，不然一条台词几段就弹几回。
  const noticedRef = useRef(new Set<string>());

  const refreshStatus = useCallback(() => {
    ttsStatus()
      .then(setStatus)
      .catch(() => setStatus({ enabled: false, autoplay: false }));
  }, []);

  useEffect(() => {
    refreshStatus();
    return () => {
      generationRef.current += 1;
      audioRef.current?.pause();
    };
  }, [refreshStatus]);

  /** 播一段，播完（或被停）才返回。 */
  const playUrl = useCallback((url: string, generation: number) => {
    return new Promise<void>((resolve) => {
      if (generation !== generationRef.current) return resolve();
      const audio = audioRef.current ?? new Audio();
      audioRef.current = audio;
      const done = () => {
        audio.onended = null;
        audio.onerror = null;
        audio.onpause = null;
        resolve();
      };
      audio.onended = done;
      audio.onerror = done;
      //  停止时 pause() 会触发这里，等待中的这一段随之结束。
      audio.onpause = () => {
        if (generation !== generationRef.current) done();
      };
      audio.src = url;
      audio.play().catch(done);
    });
  }, []);

  const runOne = useCallback(
    async (job: Job, generation: number) => {
      const { message, speaker } = job;
      const characterId = message.character_id;
      if (!characterId) return;
      setPlaying({ messageId: message.id, speaker, loading: true });
      const segments = await ttsSegments(message.text);
      if (segments.length === 0) return;
      const fetchAt = (i: number) => ttsSpeak(characterId, segments[i].text, segments[i].cue);
      let next = fetchAt(0);
      for (let i = 0; i < segments.length; i++) {
        const audio = await next;
        if (generation !== generationRef.current) return;
        if (i + 1 < segments.length) next = fetchAt(i + 1);
        if (audio.fallback && !noticedRef.current.has(audio.fallback)) {
          noticedRef.current.add(audio.fallback);
          onNoticeRef.current?.(audio.fallback);
        }
        setPlaying({ messageId: message.id, speaker, loading: false });
        await playUrl(audio.data_url, generation);
        if (generation !== generationRef.current) return;
      }
    },
    [playUrl],
  );

  const drain = useCallback(async () => {
    if (runningRef.current) return;
    runningRef.current = true;
    const generation = generationRef.current;
    try {
      while (queueRef.current.length > 0 && generation === generationRef.current) {
        const job = queueRef.current.shift()!;
        try {
          await runOne(job, generation);
        } catch (e) {
          if (generation === generationRef.current) {
            onErrorRef.current(`朗读失败：${String(e)}`);
            queueRef.current = [];
          }
        }
      }
    } finally {
      runningRef.current = false;
      if (generation === generationRef.current) setPlaying(null);
      //  停止后又有新任务进来（代数已变）：用新代数再跑一轮。
      else if (queueRef.current.length > 0) void drain();
    }
  }, [runOne]);

  const stop = useCallback(() => {
    generationRef.current += 1;
    queueRef.current = [];
    audioRef.current?.pause();
    setPlaying(null);
  }, []);

  const play = useCallback(
    (message: Message, speaker: string) => {
      stop();
      queueRef.current = [{ message, speaker }];
      void drain();
    },
    [drain, stop],
  );

  const enqueue = useCallback(
    (message: Message, speaker: string) => {
      queueRef.current.push({ message, speaker });
      void drain();
    },
    [drain],
  );

  return { status, playing, play, enqueue, stop, refreshStatus };
}
