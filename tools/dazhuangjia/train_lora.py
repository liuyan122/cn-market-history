# -*- coding: utf-8 -*-
"""
大庄家知识模型 LoRA 微调脚本（Colab T4 16GB 适用）
用法: python train_lora.py --data corpus_train.jsonl --out ./output
基座: Qwen2.5-0.6B-Instruct（默认，T4 稳跑）；可换 Qwen/Qwen2.5-1.5B-Instruct
"""
import argparse, os, json, torch
from transformers import (AutoModelForCausalLM, AutoTokenizer, BitsAndBytesConfig,
                          TrainingArguments, Trainer, DataCollatorForSeq2Seq)
from peft import LoraConfig, get_peft_model, prepare_model_for_kbit_training
from datasets import Dataset

def build_args():
    p = argparse.ArgumentParser()
    p.add_argument("--data", type=str, default="corpus_train.jsonl")
    p.add_argument("--out", type=str, default="./output")
    p.add_argument("--model", type=str, default="Qwen/Qwen2.5-0.6B-Instruct")
    p.add_argument("--epochs", type=int, default=3)
    p.add_argument("--lr", type=float, default=2e-4)
    p.add_argument("--batch", type=int, default=4)
    p.add_argument("--accum", type=int, default=4)
    p.add_argument("--maxlen", type=int, default=512)
    return p.parse_args()

def main():
    args = build_args()
    tok = AutoTokenizer.from_pretrained(args.model, trust_remote_code=True)
    if tok.pad_token is None:
        tok.pad_token = tok.eos_token

    bnb = BitsAndBytesConfig(load_in_4bit=True, bnb_4bit_quant_type="nf4",
                             bnb_4bit_compute_dtype=torch.float16,
                             bnb_4bit_use_double_quant=True)
    model = AutoModelForCausalLM.from_pretrained(
        args.model, quantization_config=bnb, device_map="auto", trust_remote_code=True)
    model = prepare_model_for_kbit_training(model)
    model.config.use_cache = False

    lora = LoraConfig(r=16, lora_alpha=32, lora_dropout=0.05, bias="none",
                      task_type="CAUSAL_LM",
                      target_modules=["q_proj","k_proj","v_proj","o_proj",
                                      "gate_proj","up_proj","down_proj"])
    model = get_peft_model(model, lora)
    model.print_trainable_parameters()

    rows = [json.loads(l) for l in open(args.data, encoding="utf-8") if l.strip()]
    def to_feats(r):
        msgs = [{"role":"user","content":r["instruction"]},
                {"role":"assistant","content":r["output"]}]
        text = tok.apply_chat_template(msgs, tokenize=True, add_generation_prompt=False)
        return {"input_ids": text, "labels": text, "attention_mask": [1]*len(text)}
    ds = Dataset.from_list(rows).map(to_feats, remove_columns=["instruction","output"])

    targs = TrainingArguments(
        output_dir=args.out, num_train_epochs=args.epochs,
        per_device_train_batch_size=args.batch, gradient_accumulation_steps=args.accum,
        learning_rate=args.lr, lr_scheduler_type="cosine", warmup_ratio=0.03,
        fp16=True, logging_steps=10, save_steps=100, save_total_limit=2,
        optim="paged_adamw_32bit", report_to=[], seed=42)

    trainer = Trainer(model=model, args=targs, train_dataset=ds,
                      data_collator=DataCollatorForSeq2Seq(tok, pad_to_multiple_of=8, return_tensors="pt", padding=True))
    trainer.train()

    # 合并导出
    merged = model.merge_and_unload()
    save_dir = os.path.join(args.out, "merged")
    merged.save_pretrained(save_dir); tok.save_pretrained(save_dir)
    print("导出完成:", save_dir)

    # 试问
    merged.eval()
    for q in ["什么是对倒？", "洗盘和出货怎么区分？", "利弗莫尔为什么多次破产？"]:
        msgs = [{"role":"user","content":q}]
        ids = tok.apply_chat_template(msgs, return_tensors="pt", add_generation_prompt=True).to(merged.device)
        out = merged.generate(ids, max_new_tokens=200, do_sample=True, temperature=0.7, top_p=0.9)
        print("\nQ:", q, "\nA:", tok.decode(out[0][ids.shape[1]:], skip_special_tokens=True))

if __name__ == "__main__":
    main()
