/**
 * 场景树（`get_scene_tree`）。
 *
 * 它是 `character_states` 位置列的**投影**，不是一张自己的表：某个角色站在
 * 那里，节点才存在；最后一个人离开，节点就消失。`node_id` 就是路径本身
 * （`城/钟楼/夜/顶层`），可直接拼、可重建、两次读取稳定。
 */
export interface SceneTreeNodeDto {
  /** `/` 连接的整条路径，节点唯一标识。 */
  node_id: string;
  /** 1 = 界，2 = 域，3 = 场，4 = 处。 */
  level: number;
  /** 这一层自己的名字（`node_id` 的最后一段）。 */
  name: string;
  /** 上一层的 `node_id`；界为 null。 */
  parent_id: string | null;
  /** 在这条路径上的角色（每一层都会列出，不只是叶子）。 */
  character_ids: string[];
  /** 其中长期评估尚未结束的角色（角标，不是剧情断言）。 */
  pending_long_term: string[];
  /** 处（level 4）是否与上层互通；缺省 = 隔音。 */
  open_to_parent?: boolean;
}

export interface SceneTreeDto {
  /** 全部节点，父在子前，兄弟按名字排。 */
  nodes: SceneTreeNodeDto[];
  /** 从界到当前场，逐层向内；空 = 故事还没有地点。 */
  current_path: string[];
}
