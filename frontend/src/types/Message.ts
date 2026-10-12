export interface Message {
  id: string;
  turn_id?: string;
  role: "user" | "character" | "system";
  text: string;
  characterName?: string;
  timestamp: number;
}
