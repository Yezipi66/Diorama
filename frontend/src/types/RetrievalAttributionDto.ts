export interface RetrievalAttributionDto {
    content_preview: string;
    position: number;
    similarity: number | null;
    inter: number;
    q_total: number;
    source: string;
    was_filtered: boolean;
    filter_reason: string | null;
}
