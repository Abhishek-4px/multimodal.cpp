// maya_norm.h: port of mithi_tts.text_norm.normalise_text (Maya Research text normaliser @ fe5e6ec, rules=True).
// Checked against the reference's output by `mithi_fe_cli norm` (tests/norm_cases.jsonl).
#pragma once

#include <string>

#include "pystr.h"

namespace mfe {

struct MayaImpl;

class MayaNormalizer {
 public:
  MayaNormalizer();
  ~MayaNormalizer();
  bool init(const std::string& data_dir, std::string* err);
  U32 normalise_text(const U32& text, const std::string& lang) const;
  U32 tn(const U32& text, const std::string& lang) const;  // tn.normalize(text, lang) (one piece)

 private:
  MayaImpl* impl_ = nullptr;
};

}  // namespace mfe
